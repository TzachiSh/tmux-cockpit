//! The board: a list of agents, who waits for you first (the default), or one
//! live-preview tile per agent behind `v`. `render` is pure over `&[Pane]` (no
//! tmux, no clock); `run` is the only impure entry.
use crate::ask::popup::{Popup, Step};
use crate::buttons::Wait;
use crate::chrome::{self, Drawn, Hit, Input, Shell, Taps, wrap};
use crate::data::fleet as facts;
use crate::data::subagents::Sub;
use crate::data::words;
use crate::data::{
    Allowance, Asker, Draft, Fleet, Pane, Part, Parts, ReadFail, State, Verdict, WAITS_FOR_YOU, Yes, fmt_age, fmt_dur, hash_rows,
    list_fleet, log,
};
use crate::push::Push;
use crate::refused::Refused;
use crate::theme::{Glyphs, SINCE, Theme, head};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::time::{Duration, Instant};
use unicode_width::UnicodeWidthStr;

pub mod both;
mod live;
pub mod message;
mod top;
mod waiting;
use live::{Back, Shot, Wants, screen_lines};
pub(crate) use top::tells;
pub(crate) use waiting::{Waiting, same_talk};

/// The narrowest tile whose two header lines still carry the meaning.
const MIN_TILE_W: u16 = 48;

pub struct View<'a> {
    /// in the order they show ([`arrange`])
    pub panes: &'a [Pane],
    /// previews, indexed like `panes`. `None` is a
    /// failed capture-pane, which is "the pane is gone", not an empty pane.
    pub pvs: &'a [Option<String>],
    pub th: &'a Theme,
    pub sel: usize,
    /// first visible grid row
    pub top: usize,
    /// the epoch second that the signs blink by
    pub clock: u64,
    pub note: Option<&'a Note>,
    /// the help's scroll offset while it is open
    pub help: Option<usize>,
    /// [`by_number`]
    pub go: Option<&'a (String, String)>,
    /// seconds since the last good read, while reads fail or hang
    pub stale: Option<u64>,
    /// tmux has not answered for long enough to say so over the tiles (D16)
    pub lost: bool,
    /// no read has worked since the board opened: no age, no tiles to vouch for
    pub never: bool,
    /// why the newest fetch gave no panes, which the lost card names: the tmux call it failed on
    /// (#2378), or a listing tmux cut at each read (#2718); `None` while no fetch has failed since
    /// the last good one
    pub cause: Option<&'a ReadFail>,
    /// the list and its selection; `None` draws the tiles (`v`)
    pub list: Option<&'a Nav>,
    /// the confirm over either layout, which then owns the keys (D18)
    pub confirm: Option<&'a Confirm>,
    /// #1738: why the agent view cannot poll, `@cockpit_poll_err` at the last good read; "" for none
    pub poll_err: &'a str,
}

/// Three missed 1 s ticks: a read that hangs is as stale as three that failed.
const HUNG: Duration = Duration::from_secs(3);
/// #291: a fetch slower than this is logged; a quick one is not
const SLOW_TICK: Duration = Duration::from_millis(500);

/// What the key loop knows about its reads. The clock is passed in, so the
/// stale rules are tested without one.
#[derive(Clone, Debug)]
pub struct Reads {
    pub start: Instant,
    /// when the last snapshot of any kind arrived; `start` before the first
    pub snap: Instant,
    pub good: Option<Instant>,
    /// failed reads in a row
    pub fails: u32,
    /// how the newest of them failed (#2378), `None` after a good read
    pub fail: Option<ReadFail>,
}

impl Reads {
    pub fn new(now: Instant) -> Self {
        Self {
            start: now,
            snap: now,
            good: None,
            fails: 0,
            fail: None,
        }
    }

    /// A fetch's outcome: `None` a good read, else how tmux failed it.
    pub fn got(&mut self, fail: Option<ReadFail>, now: Instant) {
        self.snap = now;
        if fail.is_none() {
            (self.good, self.fails) = (Some(now), 0);
        } else {
            self.fails += 1;
        }
        self.fail = fail;
    }

    /// Seconds since the last good read, once a read fails or the worker has
    /// been silent for [`HUNG`]: tmux can block a read rather than fail it.
    pub fn stale(&self, now: Instant) -> Option<u64> {
        let hung = now.saturating_duration_since(self.snap) >= HUNG;
        (self.fails > 0 || hung).then(|| now.saturating_duration_since(self.good.unwrap_or(self.start)).as_secs())
    }

    /// D16: the card covers the list after 30 s or three failed
    /// reads in a row, and at once when no read has ever worked.
    pub fn lost(&self, now: Instant) -> bool {
        let stale = self.stale(now);
        stale.is_some_and(|s| s >= 30) || self.fails >= 3 || (stale.is_some() && self.good.is_none())
    }
}

/// The mark of the agent whose pane the board was opened from ([`Pane::here`]), behind its name.
fn here_mark(th: &Theme) -> Span<'static> {
    Span::styled(th.g.here, Style::new().fg(th.accent))
}

fn pane_num(id: &str) -> u64 {
    id.trim_start_matches('%').parse().unwrap_or(u64::MAX)
}

/// Where an agent stands on a board that is sorted now (#3281), `calls` when it is [`stuck`] or [`Pane::calls_back`]. One
/// that ended waits on nobody.
fn part_of(p: &Pane, calls: bool) -> Part {
    match p.state {
        _ if urgent(p) || calls => Part::Needs,
        _ if p.works() => Part::Running,
        State::Behind if !p.ended => Part::Behind,
        _ if p.here => Part::Here,
        _ => Part::Done,
    }
}

/// Whether `p` stands on top of the board though it asks nothing and did not fail.
fn raised(p: &Pane, now: u64) -> bool {
    stuck(p, now) || p.calls_back(now)
}

/// #3281: the agents as the board opens on them: who waits for you, then who failed,
/// then who is [`stuck`], then whose answer you have not seen, then who runs, then the rest, each part by session and window. The first nine get a digit, and
/// those that are done only once the tiles show them ([`number_done`]).
fn sorted(mut ps: Vec<Pane>, calls: impl Fn(&Pane) -> bool) -> Vec<Pane> {
    for p in &mut ps {
        p.part = part_of(p, calls(p));
    }
    ps.sort_by_cached_key(|p| {
        let need = match p.state {
            _ if p.part != Part::Needs => 0,
            State::NeedsInput => 0,
            State::Error => 1,
            State::Behind => 2,
            _ => 3,
        };
        let window = window(p).parse().unwrap_or(u64::MAX);
        (p.part, need, session(p).to_string(), window, pane_num(&p.id))
    });
    for (p, n) in ps.iter_mut().filter(|p| p.part != Part::Done).zip(1..=9) {
        p.num = n;
    }
    ps
}

/// The sessions that the rows of the list name.
#[derive(Clone, Debug, Default, PartialEq)]
struct Sessions {
    /// the cells of the longest one, 0 when all agents are in one: then no row names it. It is set with the order, so that no
    /// column moves while the board is open
    w: usize,
    /// each that the board has seen, in the order it came, so that the number of one never changes ([`cut_apart`])
    names: Vec<String>,
}

impl Sessions {
    /// Takes in the sessions of the panes read, which the list `sorts` now or not.
    fn meet(&mut self, ps: &[Pane], sorts: bool) {
        let mut new: Vec<&str> = ps.iter().map(session).filter(|s| !self.names.iter().any(|n| n == s)).collect();
        new.sort_unstable();
        new.dedup();
        self.names.extend(new.into_iter().map(String::from));
        if sorts {
            let one = ps.iter().all(|p| session(p) == session(&ps[0]));
            let longest = ps.iter().map(|p| session(p).width()).max().unwrap_or(0);
            self.w = if one { 0 } else { longest };
        }
    }
}

/// The agents that are done get their digits when the tiles first draw them: the ones after `last`, as a new agent does
/// ([`arrange`]). None gets one while a sort is due, as the sort gives them all.
pub fn number_done(ps: &mut [Pane], last: &mut Option<u8>) {
    for p in ps.iter_mut().filter(|p| p.part == Part::Done && p.num == 0) {
        if last.is_some() {
            p.num = next_digit(last);
        }
    }
}

/// The digit after `last`, the highest one given, or 0 for none after 9.
fn next_digit(last: &mut Option<u8>) -> u8 {
    let n = last.unwrap_or(0) + 1;
    if n > 9 {
        return 0;
    }
    *last = Some(n);
    n
}

/// #3281: the panes of a later read. Each keeps the place and the digit it has in `was`, the panes on
/// screen, whatever its state is now, so no row moves under a finger. A new one, and one under the done
/// line that has work again, comes in as the last row of those that work. A row keeps the digit it has. One with none gets
/// the digit after `last`, the highest given since the order was set, which is now where `last` is `None`. The
/// digit of an agent that is gone goes to nobody else, as a finger may remember it.
pub fn arrange(was: &[Pane], mut ps: Vec<Pane>, last: &mut Option<u8>, now: u64) -> Vec<Pane> {
    if last.is_none() {
        let ps = sorted(ps, |p| raised(p, now));
        *last = (!ps.is_empty()).then(|| ps.iter().map(|p| p.num).max().unwrap_or(0));
        return ps;
    }
    ps.sort_by_key(|p| pane_num(&p.id));
    let mut out: Vec<Pane> = Vec::with_capacity(ps.len());
    for o in was {
        if let Some(i) = ps
            .iter()
            .position(|p| p.id == o.id && (o.part != Part::Done || part_of(p, false) == Part::Done))
        {
            out.push(Pane {
                part: o.part,
                num: o.num,
                ..ps.remove(i)
            });
        }
    }
    for p in ps {
        let at = out.iter().position(|o| o.part >= Part::Behind).unwrap_or(out.len());
        let num = match was.iter().find(|o| o.id == p.id).map_or(0, |o| o.num) {
            0 => next_digit(last),
            own => own,
        };
        out.insert(
            at,
            Pane {
                part: Part::Running,
                num,
                ..p
            },
        );
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Grid {
    pub cols: usize,
    pub rows: usize,
    pub rows_shown: usize,
    pub full: bool,
}

/// The density ladder. Tile height is `avail / rows_shown`, so a half-empty last
/// row renders normal tiles and blank space.
pub fn grid(area: Rect, n: usize) -> Grid {
    let cols = ((area.width / MIN_TILE_W) as usize).clamp(1, 3).min(n.max(1));
    let rows = n.div_ceil(cols).max(1);
    let avail = chrome::room(area).rows();
    let rows_shown = if avail / rows >= 5 { rows } else { (avail / 5).max(1).min(rows) };
    Grid {
        cols,
        rows,
        rows_shown,
        full: avail / rows_shown >= 7,
    }
}

/// Under this width a row would lie about which agent it names, and under this height there is no room for
/// a tile with its border, its header and one row, between the first row and the key line.
pub const LEAST: (u16, u16) = (40, 8);

/// The rows of a popup that shows a list of `list` rows: its border, the empty row over the key line, and the key line are
/// counted.
pub fn height(list: u32) -> u32 {
    u32::from(top::MOST) + list + 4
}

/// The fields of a pane that [`listed`] reads: its id, whether it is an agent, whether its border's circle blinks, which goes
/// by the rule of [`stuck`], and its state.
pub(crate) fn listed_fields() -> String {
    format!(
        "#{{pane_id}} {} #{{E:@cockpit_calls_pane}} #{{@panestate}}",
        crate::data::GLOB_FIELD
    )
}

/// How many rows the list of a board that opens now has, of the panes in `said`, each its [`listed_fields`], opened from the pane
/// `from`. One that is as high leaves its done agents as the last board had them.
pub(crate) fn listed(said: &[String], from: &str) -> u32 {
    let done = state_path().and_then(|p| read_state(&p).ok().flatten()).is_some_and(|s| s.done);
    let mut calls = HashSet::new();
    let ps: Vec<Pane> = said
        .iter()
        .filter_map(|l| {
            let [id, agent, call, state] = l.splitn(4, ' ').collect::<Vec<_>>()[..] else {
                return None;
            };
            let (state, here) = (State::from(state), id == from);
            if call == "1" && state == State::Behind {
                calls.insert(id);
            }
            // a pane with no state is an idle agent, or no agent
            (state != State::Unknown || agent == "1").then(|| Pane {
                id: id.into(),
                state,
                here,
                ..Default::default()
            })
        })
        .collect();
    rows(&sorted(ps, |p| calls.contains(p.id.as_str())), "", done).len() as u32
}

/// Under the floor the card hides the board, so only its way out does anything.
pub fn too_small(area: Rect) -> bool {
    chrome::too_small(screen(area), LEAST)
}

/// The whole screen of the board that has `area` of it ([`under_line`]). The line above the list comes and goes, so what
/// must not change with it asks the screen: the floor, the help, a window over the board and [`Nav::head`].
fn screen(area: Rect) -> Rect {
    Rect {
        y: 0,
        height: area.bottom(),
        ..area
    }
}

pub fn render(f: &mut Frame, area: Rect, v: &View) -> Drawn {
    // #2880: a confirm whose question is still read shows once its read has run SHOWN_AFTER
    let v = &View {
        confirm: v.confirm.filter(|c| c.shown(Instant::now())),
        ..*v
    };
    if let Some(card) = chrome::small(f, area, v.th, LEAST) {
        // who waits matters most where nothing else shows
        chrome::name_border(&v.th.g, area, BOARD, chrome::Fact::Name(&counts(v, area.width.saturating_sub(4))));
        return card;
    }
    if let Some(top) = v.help {
        let list = v.list.is_some();
        let (ks, marks) = match v.confirm {
            Some(c) => (confirm_help_rows(c.all.is_some()), vec![]),
            None => help_rows(v.th, list, v.go).into_iter().unzip(),
        };
        return chrome::help_marks(f, area, v.th, &ks, &marks, top).2;
    }
    let area = if v.confirm.is_some() { area } else { under_line(area, v.says()) };
    let mut drawn = board(f, area, v);
    // over whatever the board shows, but a question has the key line
    if let Some(n) = v.note.filter(|_| v.confirm.is_none()) {
        let most = v.list.map_or(NOTE_ROWS, |nav| nav.note_rows(v.panes));
        draw_note(f, area, v.th, n, most, &mut drawn);
    }
    drawn
}

/// The board in `area` without its note: no agents, a question, the list or the tiles.
fn board(f: &mut Frame, area: Rect, v: &View) -> Drawn {
    if v.panes.is_empty() {
        let drawn = frame(f, area, v, vec![], String::new());
        let at = chrome::room(area);
        // a board that never read its agents can't say that there are none
        if v.lost {
            lost(f, at.body, v);
        } else {
            let say = wrap("No agents yet. Start claude in any pane, and it shows up here.", at.cols());
            f.render_widget(Paragraph::new(say.join("\n")).style(Style::new().fg(v.th.meta)), at.body);
        }
        return drawn;
    }
    if let Some(c) = v.confirm {
        let rows = c.rows(area, &v.th.g);
        let mut hints = confirm_hints(&v.th.g, c.yes, "back", rows);
        if c.all.is_some() {
            // `y` could mean either: it is the agent's
            hints
                .iter_mut()
                .filter(|(k, _)| k == "y")
                .for_each(|(_, v)| *v = "this agent".into());
        }
        let mut drawn = frame(f, area, v, hints, String::new());
        let yes = c
            .kill
            .as_ref()
            .map_or_else(|| format!("{} {}", c.verb(), c.target), |k| k.yes.clone());
        let all = c.all.as_ref().map(|(s, who)| format!("{} {who} in {s}", c.verb()));
        let mut answers = vec![chrome::NO];
        answers.extend([Some(&yes), all.as_ref()].into_iter().flatten().map(|text| chrome::Answer {
            text,
            ..Default::default()
        }));
        let body = chrome::room(area).body;
        let ask = chrome::Choice {
            say: &c.ask,
            lost: &c.lost,
            rows: &answers,
            lit: rows,
        };
        chrome::choice(f, area, body, v.th, &ask, &mut drawn);
        return drawn;
    }
    let drawn = match v.list {
        Some(nav) => list_board(f, area, v, nav),
        None => grid_board(f, area, v),
    };
    if v.lost {
        lost(f, chrome::room(area).body, v);
    }
    drawn
}

/// Draws the frame of the board: its first row, and the key line with `hints` before `?` and `esc`, or the note in
/// its place. A confirm's and the find's hints name their own.
fn frame(f: &mut Frame, area: Rect, v: &View, mut hints: Vec<(String, String)>, count: String) -> Drawn {
    let note = v.note.filter(|_| v.confirm.is_none());
    // no action works then, but a question and the find field keep their own keys
    if v.lost && v.confirm.is_none() {
        hints.retain(|(k, _)| ["?", "F1", "esc"].contains(&k.as_str()));
        hints.insert(0, ("^L".into(), "retry".into()));
    }
    if !hints.iter().any(|(k, _)| k == "esc") {
        hints.extend(chrome::pairs(&[("?", "keys"), ("esc", "close")]));
    }
    let verb = v.confirm.map(Confirm::verb);
    let screen = screen(area);
    let title = chrome::room(screen).first;
    let at = chrome::room(area);
    let counts = match v.confirm {
        Some(_) => String::new(),
        None => counts(
            v,
            if title.height == 0 {
                screen.width.saturating_sub(4)
            } else {
                title.width
            },
        ),
    };
    let shell = Shell {
        title: Some(match (v.confirm.map(|c| &c.title), &verb) {
            (Some((name, fact)), _) if !name.is_empty() => (name, chrome::Fact::Name(fact)),
            (_, Some(verb)) => (verb, chrome::Fact::NONE),
            _ => (BOARD, chrome::Fact::Name(&counts)),
        }),
        hints: if note.is_some() { vec![] } else { hints },
        count: if note.is_some() { String::new() } else { count },
    };
    let drawn = shell.draw_at(
        f,
        screen,
        &chrome::Areas {
            first: title,
            ..chrome::room(area)
        },
        v.th,
    );
    // the row over the list: the empty one, or that of `under_line`
    if v.confirm.is_none() && at.body.y > title.bottom() {
        let row = Rect {
            y: at.body.y - 1,
            height: 1,
            ..at.body
        };
        line_above(f, row, v);
    }
    drawn
}

fn grid_board(f: &mut Frame, area: Rect, v: &View) -> Drawn {
    let n = v.panes.len();
    // View.top is caller-supplied, and the terminal can shrink under it or the line above take a row
    let (sel, top, g) = fit(area, n, v.sel, v.top);
    let v = &View { top, ..*v };
    let p = &v.panes[sel];
    let count = format!("{} of {n}", sel + 1);
    let mut drawn = frame(f, area, v, keys_on(v, Some(p)), count);
    // the tiles have frames of their own, so they take the margin too
    let all = Rect {
        x: area.x,
        width: area.width,
        ..chrome::room(area).body
    };
    tiles(f, all, v, &g, &mut drawn);
    drawn.list = Some(rows_at(all, v.top));
    drawn
}

/// [`Drawn::list`] of rows drawn in `at` from `top` on: they are others under a finger when either changes.
fn rows_at(at: Rect, top: usize) -> u64 {
    u64::from(at.y) << 32 | top as u64
}

/// The board's name in its border, or in the first row of a window of its own.
const BOARD: &str = "Board";

/// Who waits, what failed, what works and what left something running, for the border, in the `w` cells it has with the name.
/// What does not fit drops whole, from the last one up.
fn counts(v: &View, w: u16) -> String {
    let many = |s: State| v.panes.iter().filter(|p| !p.ended && p.state == s).count();
    let wait = many(State::NeedsInput);
    let mut says: Vec<String> = [
        (wait, waits(wait)),
        (many(State::Error), "failed"),
        (many(State::Running), "working"),
        (many(State::Behind), "in background"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, word)| format!("{n} {word}"))
    .collect();
    let sep = format!(" {} ", v.th.g.dot);
    while !says.is_empty() && BOARD.len() + 2 + says.join(&sep).width() > usize::from(w) {
        says.pop();
    }
    says.join(&sep)
}

impl View<'_> {
    /// Whether [`line_above`] has something to say.
    fn says(&self) -> bool {
        line_says(self.stale.is_some() && !self.never, self.poll_err, self.list)
    }
}

fn line_says(stale: bool, poll_err: &str, list: Option<&Nav>) -> bool {
    stale || !poll_err.is_empty() || list.is_some_and(|n| (n.filtering() && !n.field) || !n.msg.waits().is_empty())
}

/// The agents in `names` that words from before a restart of tmux wait for (#3428), in `w` columns: with their names
/// when those fit, else with as many whole names as fit, and with the count alone when not one does. The names have
/// the color of an agent's name, and the words around them the dim one.
fn words_wait(names: &[String], w: usize, th: &Theme) -> Option<Vec<Span<'static>>> {
    const WAIT: &str = "Words wait for ";
    let (dim, name) = (Style::new().fg(th.meta), Style::new().fg(th.value));
    let count = match names.len() {
        0 => return None,
        1 => "Words wait for 1 agent that doesn't run".to_string(),
        n => format!("Words wait for {n} agents that don't run"),
    };
    let all = names.join(", ");
    if count.width() + 2 + all.width() <= w {
        return Some(vec![Span::styled(format!("{count}: "), dim), Span::styled(all, name)]);
    }
    // as many whole names as fit, and how many more
    for k in (1..=names.len()).rev() {
        let (some, more) = (names[..k].join(", "), names.len() - k);
        let more = if more > 0 { format!(" and {more} more") } else { String::new() };
        if WAIT.width() + some.width() + more.width() <= w {
            return Some(vec![Span::styled(WAIT, dim), Span::styled(some, name), Span::styled(more, dim)]);
        }
    }
    Some(vec![Span::styled(th.g.trunc(&count, w), dim)])
}

/// The board's part of the screen `area`: under the row of [`line_above`] when it `says` something and no empty row
/// stands over the list. [`screen`] gives the whole of it back.
fn under_line(area: Rect, says: bool) -> Rect {
    if !says || too_small(area) || chrome::roomy(area) {
        return area;
    }
    Rect {
        y: area.y + 1,
        height: area.height - 1,
        ..area
    }
}

/// Says that reads fail, with the age of the rows behind it.
const NOT_UPDATED: &str = "not updated";

fn not_updated(th: &Theme) -> Span<'static> {
    Span::styled(NOT_UPDATED, Style::new().fg(th.error))
}

/// The line over the list, only when there is something to say: [`NOT_UPDATED`] while reads fail, why the agent view cannot
/// poll (#1738), the agents that words wait for ([`words_wait`]), and a filter that is kept. The reason is cut to fit beside that age. Parts that still do not
/// fit drop whole, the filter first and the age last, as only it says that a read failed.
fn line_above(f: &mut Frame, area: Rect, v: &View) {
    let th = v.th;
    let sep = ", ";
    let w = usize::from(area.width);
    // (drop rank, text): the lowest rank goes first
    let mut parts = vec![];
    let stale = v
        .stale
        .filter(|_| !v.never)
        .map(|s| format!("{} for {}", not_updated(th).content, fmt_age(s)));
    let stale_w = stale.as_ref().map_or(0, |s| s.width() + sep.width());
    if let Some(s) = stale {
        parts.push((4, vec![Span::styled(s, not_updated(th).style)]));
    }
    if !v.poll_err.is_empty() {
        let why = format!("{} cockpit: {}", th.g.error, old_states().shown());
        let why = th.g.trunc(&why, w.saturating_sub(stale_w));
        parts.push((3, vec![Span::styled(why, Style::new().fg(th.needs))]));
    }
    if let Some(words) = v.list.and_then(|n| words_wait(n.msg.waits(), w, th)) {
        parts.push((2, words));
    }
    if let Some(nav) = v.list.filter(|n| n.filtering() && !n.field) {
        let find = format!("Find: {}", th.g.trunc(nav.filter.trim(), 24));
        parts.push((1, vec![Span::styled(find, Style::new().fg(th.value))]));
    }
    let wide = |part: &[Span]| part.iter().map(Span::width).sum::<usize>();
    while parts.iter().map(|p| wide(&p.1) + sep.width()).sum::<usize>() > w + sep.width() {
        let Some(k) = (0..parts.len()).min_by_key(|&k| parts[k].0) else {
            break;
        };
        parts.remove(k);
    }
    let mut spans = vec![];
    for (i, (_, part)) in parts.into_iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled(sep, Style::new().fg(th.meta)));
        }
        spans.extend(part);
    }
    f.render_widget(Line::from(spans), area);
}

/// The sentence for a poller that says it can't watch the agents. [`run`] logs its reason.
fn old_states() -> Refused {
    Refused::see_log("", crate::data::STATE_OLD)
}

/// The hints for what has the keys. `p` is the selected agent, which decides the extras offered (#301).
fn keys_on(v: &View, p: Option<&Pane>) -> Vec<(String, String)> {
    let live = Pane::default();
    let mut ks = match v.list {
        None => hints_on(&v.th.g, p.unwrap_or(&live)),
        // all are done and hidden, so no key has an agent to act on
        Some(_) if p.is_none() => vec![],
        Some(nav) => chrome::pairs(&[
            ("Enter", "open"),
            match p {
                Some(p) if needs(p) => ("a", "answer"),
                Some(p) if p.calls_back(nav.clock) => ("s", "seen"),
                _ => ("", ""),
            },
            ("i", "all details"),
            ("r", "changes"),
            ("w", if nav.live { "hide live" } else { "live" }),
        ]),
    };
    ks.retain(|(k, _)| !k.is_empty() || v.list.is_none());
    // beside the live screen the key for a message has the place of the help's, and an agent that asks takes none
    if v.list.is_some_and(|n| n.live) && p.is_some_and(needs) {
        ks.retain(|(k, _)| k != "r");
        ks.extend(chrome::pairs(&[("esc", "close")]));
    } else if v.list.is_some_and(|n| n.live) && p.is_some() {
        ks.extend(chrome::pairs(&[(v.th.g.key_tab, "message"), ("esc", "close")]));
    } else if v.list.is_some() {
        // short beside a key for the agent, so that both fit 44 columns
        let help = if ks.iter().any(|(k, _)| k == "a" || k == "s") {
            "keys"
        } else {
            "signs and keys"
        };
        ks.extend(chrome::pairs(&[("?", help), ("esc", "close")]));
    }
    // a kept filter: esc clears it before it closes anything (7.1)
    if v.list.is_some_and(|n| n.filtering()) {
        ks.retain(|(k, _)| k != "esc");
        ks.push(("esc".into(), "clear filter".into()));
    }
    ks
}

/// The way out of a failure note.
const DISMISS: &str = "esc dismiss";

/// The most rows of a failure note.
const NOTE_ROWS: usize = 3;

/// Draws `n` on the key line. A failure that does not fit there takes up to `most` rows, over what the rows above
/// show: none of them moves, and all are back when it goes.
fn draw_note(f: &mut Frame, area: Rect, th: &Theme, n: &Note, most: usize, drawn: &mut Drawn) {
    let at = chrome::room(area);
    let lines = note_lines(th, n, at.keys.width.into(), most.min(1 + at.rows()));
    let rows = lines.len() as u16;
    let on = Rect {
        y: at.keys.bottom().saturating_sub(rows),
        height: rows,
        ..at.keys
    };
    let whole = Rect {
        x: area.x,
        width: area.width,
        ..on
    };
    if n.failed {
        // a tap on the note is none on a row under it
        drawn.cover(whole, Hit::Key(KeyCode::Esc.into()));
    }
    f.render_widget(Clear, whole);
    f.render_widget(Paragraph::new(lines), on);
}

/// `n` in rows of `w`, `most` at the most. A failure starts with the glyph tier's cross and ends with its way out,
/// [`DISMISS`] (D20). What does not fit is cut at its start, as its end says what to do.
fn note_lines(th: &Theme, n: &Note, w: usize, most: usize) -> Vec<Line<'static>> {
    let g = &th.g;
    if !n.failed {
        return vec![Line::styled(g.trunc(&n.text, w), Style::new().fg(th.value))];
    }
    let tail = format!(" {} ", g.dot);
    // the rows after the first start under its text
    let sign = g.error.width() + 1;
    let room = w.saturating_sub(sign);
    let left = room.saturating_sub(tail.width() + DISMISS.width());
    // the way out stands behind the text, or on a row of its own
    let rows_of = |text: &str| {
        let mut rows = wrap(text, room);
        if rows.last().is_some_and(|last| last.width() > left) {
            rows.push(String::new());
        }
        rows
    };
    let mut rows = rows_of(&n.text);
    let mut rest = n.text.as_str();
    while rows.len() > most {
        let Some((_, after)) = rest.split_once(' ') else {
            // one word alone is too long
            rows = vec![g.trunc(rest, left)];
            break;
        };
        rest = after;
        rows = rows_of(&format!("{}{rest}", g.ellipsis));
    }
    let last = rows.pop().unwrap_or_default();
    let tail = if last.is_empty() { String::new() } else { tail };
    let red = Style::new().fg(th.needs);
    let start = |k: usize| if k == 0 { format!("{} ", g.error) } else { " ".repeat(sign) };
    let mut lines: Vec<Line> = rows
        .iter()
        .enumerate()
        .map(|(k, row)| Line::styled(format!("{}{row}", start(k)), red))
        .collect();
    lines.push(Line::from(vec![
        Span::styled(format!("{}{last}", start(rows.len())), red),
        Span::styled(tail, Style::new().fg(th.value)),
        Span::styled(&DISMISS[..3], Style::new().fg(th.accent)),
        Span::styled(&DISMISS[3..], Style::new().fg(th.value)),
    ]));
    lines
}

/// The footer's hints on the agent `p` from the key table, in priority order: first `Enter`, then the key that fits the
/// agent, `a` on a ! and `r` on a ◆, and only the extras `p` is offered (#301).
pub fn hints_on(g: &Glyphs, p: &Pane) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = KEYS
        .iter()
        .filter(|k| k.on.shown(false) && !k.hint.is_empty())
        .map(|k| {
            // the key line's own names: Enter, and esc for what closes (#3238)
            let key = match k.keys.split_whitespace().next().unwrap_or(k.keys) {
                "q" => "esc".to_string(),
                k => names(g, k),
            };
            (key, k.hint.to_string())
        })
        .collect();
    // the second key fits the agent, and where none does its place stays empty, so that no other key moves
    let second = match () {
        _ if needs(p) => ("a", "answer"),
        _ if p.review == "pending" => ("r", "review"),
        _ => ("", "       "),
    };
    out.insert(1.min(out.len()), (second.0.into(), second.1.into()));
    // #228's actions go last before `?`, so the cut takes them first
    let at = out.iter().position(|(k, _)| k == "?").unwrap_or(out.len());
    let on = EXTRAS.iter().filter(|e| (e.offered)(p));
    out.splice(at..at, on.map(|e| (e.key.to_string(), e.label.to_string())));
    out
}

/// The key table speaks unicode; the ascii tier names the keys instead.
pub(crate) fn names(g: &Glyphs, s: &str) -> String {
    if !g.ascii {
        return s.to_string();
    }
    s.replace("⇧⇥", g.key_backtab)
        .replace('⇥', g.key_tab)
        .replace('←', g.key_left)
        .replace('→', g.key_right)
        .replace("↑ ↓", g.key_updown)
}

/// The redraw gate's extra input: `hash_rows` skips the ages, so hash the rail's
/// rendered text, which changes only when the printed age does. The allowance's
/// countdown goes in the same way, as printed (#1600). Each part of it also says
/// whether it warns, which changes its colour and not its text (#1709). Each preview,
/// then each pane's ages, since its last words, [`lasts`], since it is quiet and of what it runs, and its allowance, is one entry opened by `\u{2}`, in pane order,
/// so text that moves to another pane changes the gate's (#1855).
pub fn gate_extra(ps: &[Pane], pvs: &[Option<String>], now: u64) -> String {
    let previews = pvs.iter().map(|p| p.as_deref().unwrap_or("\u{1}").to_string());
    let panes = ps.iter().map(|p| {
        let mut e: String = [p.since, lasts(p, now), p.quiet_at.map(|t| now.saturating_sub(t))]
            .into_iter()
            .flatten()
            .map(fmt_age)
            .collect();
        let tasks = p.behind.iter().map(|b| task_time(b, now));
        let commands = p.commands.iter().filter_map(|c| c.at).map(|at| fmt_age(now.saturating_sub(at)));
        e.extend(tasks.chain(commands));
        e.extend(
            p.allow
                .iter()
                .flat_map(|a| allow_parts(a, Limits::All))
                .map(|(s, tone)| format!("{s}{tone:?}")),
        );
        e
    });
    let mut out = String::new();
    for e in previews.chain(panes) {
        out.push('\u{2}');
        out.push_str(&e);
    }
    out
}

fn tiles(f: &mut Frame, area: Rect, v: &View, g: &Grid, drawn: &mut Drawn) {
    let rows = Layout::vertical(vec![Constraint::Ratio(1, g.rows_shown as u32); g.rows_shown]).split(area);
    for (r, row) in rows.iter().enumerate() {
        let cells = Layout::horizontal(vec![Constraint::Ratio(1, g.cols as u32); g.cols]).split(*row);
        for (c, cell) in cells.iter().enumerate() {
            let k = (v.top + r) * g.cols + c;
            let Some(p) = v.panes.get(k) else { continue };
            if !v.lost {
                drawn.add(*cell, Hit::Row(k));
            }
            // a short pvs is "not fetched yet" and draws nothing; a stored
            // None is a failed capture and says so
            let pv = v.pvs.get(k).map(|o| o.as_deref());
            tile(f, *cell, p, pv, k == v.sel, v.clock, g.full, v.th);
        }
    }
}

fn dimmed(p: &Pane) -> bool {
    p.ended || p.state >= State::Done
}

/// #301: an ended agent waits on nobody, whatever @panestate it was left with.
fn needs(p: &Pane) -> bool {
    p.state == State::NeedsInput && !p.ended
}

/// The row's state glyph at the second `now`: an ended agent has its own, never the `!` it died on.
fn glyph(th: &Theme, p: &Pane, now: u64) -> (&'static str, ratatui::style::Color) {
    if p.ended { (th.g.ended, th.meta) } else { p.sign(th, now) }
}

/// [`glyph`] in the list: a done agent with changes for you to review has their mark in its place. One that [`calls`]
/// is dim in some seconds.
fn row_sign(th: &Theme, p: &Pane, now: u64) -> (&'static str, Style) {
    let (sign, color) = match p.state {
        State::Done if !p.ended && p.review == "pending" => th.review_mark("pending"),
        _ => glyph(th, p, now),
    };
    (sign, if calls(p, now) { th.dim(color) } else { Style::new().fg(color) })
}

/// Whether the sign of `p`, which blinks to call you, is dim at the second `now`: every other second for one that waits
/// for you, and for one that is [`stuck`]. One that left something running and is quiet for 3 hours is dim one second of six.
fn calls(p: &Pane, now: u64) -> bool {
    match blinks_from(p, now) {
        _ if needs(p) => now % 2 == 1,
        Some(from) => now % if from == SINCE[1] { 2 } else { 6 } == 1,
        None => false,
    }
}

/// Whether the yellow sign of `p` blinks like the `!`, as its work may be stuck. In the tabs and borders only this blinks,
/// `@cockpit_calls_tab` and `@cockpit_calls_pane` in statusbar.conf.
fn stuck(p: &Pane, now: u64) -> bool {
    blinks_from(p, now) == Some(SINCE[1])
}

/// The age from which the yellow sign of `p` blinks as it does at `now`. None for one that doesn't, as when someone has
/// opened the pane since that age.
fn blinks_from(p: &Pane, now: u64) -> Option<u64> {
    let (began, _) = p.began().filter(|_| !p.ended)?;
    let from = SINCE.into_iter().rev().find(|from| now.saturating_sub(began) >= *from)?;
    p.opened.is_none_or(|o| o < began + from).then_some(from)
}

/// For how long agent `p` has been as it is, at `now`: since its turn began, since it ended with something
/// still running, or since its last words. None where nobody saw a turn's start.
fn lasts(p: &Pane, now: u64) -> Option<u64> {
    match p.state {
        State::Running if !p.ended => p.turn.0.map(|start| now.saturating_sub(start)),
        State::Behind if !p.ended => p.began().map(|(t, _)| now.saturating_sub(t)),
        // idle has no age worth reading
        State::Unknown => None,
        _ => p.since,
    }
}

/// [`lasts`] as text, with a `+` where cockpit counts only from when it first saw what runs.
fn time_of(p: &Pane, now: u64) -> String {
    let more = p.began().is_some_and(|(_, seen)| seen && !p.ended);
    lasts(p, now).map_or(String::new(), |s| age_text(s, more))
}

fn age_text(s: u64, more: bool) -> String {
    format!("{}{}", fmt_age(s), if more { "+" } else { "" })
}

/// For how long the task `b` has run.
fn task_time(b: &crate::behind::Behind, now: u64) -> String {
    b.start.map(|t| age_text(now.saturating_sub(t), b.seen)).unwrap_or_default()
}

/// What `b`, which `p` runs in the background, is: in the agent's words, else its command, else its kind.
fn runs(p: &Pane, b: &crate::behind::Behind) -> String {
    use crate::behind::Kind;
    if let Some(c) = p.command_of(b) {
        return if c.desc.is_empty() { c.line.clone() } else { c.desc.clone() };
    }
    let kind = match b.kind {
        Kind::Shell if !b.words.is_empty() => &words::past_cd(&b.words),
        _ if !b.words.is_empty() && b.kind != Kind::More => &b.words,
        Kind::Shell => "a command",
        Kind::Agent | Kind::Child | Kind::Call => "a subagent",
        Kind::Teammate => "a teammate",
        Kind::Monitor => "a monitor",
        Kind::Workflow => "a workflow",
        Kind::More => "more than it can list",
    };
    kind.to_string()
}

/// What still runs behind the ended turn of `p`, the newest of it, and how many more do.
fn left_running(p: &Pane) -> Option<(String, usize)> {
    let (first, rest) = p.behind.split_first()?;
    Some((runs(p, first), rest.iter().map(count).sum()))
}

/// How many tasks the entry `b` stands for.
fn count(b: &crate::behind::Behind) -> usize {
    match b.kind {
        crate::behind::Kind::More => b.words.parse().unwrap_or(1),
        _ => 1,
    }
}

/// The age of the oldest task of `p` beside the one that is shown, once that is old enough for a half circle. None while the
/// start of one isn't known, as that may be the oldest.
fn oldest(p: &Pane, now: u64) -> Option<String> {
    let all = p.behind.get(1..).filter(|_| p.behind.iter().all(|b| b.start.is_some()))?;
    let b = all.last()?;
    let old = now.saturating_sub(b.start?) >= crate::theme::SINCE[0];
    old.then(|| format!("oldest {}", task_time(b, now)))
}

/// [`left_running`] with its own age, on one line.
pub(crate) fn still_runs(p: &Pane, now: u64) -> String {
    let Some((what, more)) = left_running(p) else {
        return String::new();
    };
    let more = if more > 0 { format!(", {more} more") } else { String::new() };
    format!("{what} {}{more}", p.behind.first().map_or(String::new(), |b| task_time(b, now)))
}

/// What the agent does, for its row and its tile (#3281), as a kind and its text: the question it waits
/// with, what failed, the last thing it said once it is done, else its newest tool call.
fn doing(p: &Pane) -> (&'static str, String) {
    match p.state {
        State::NeedsInput if !p.msg.is_empty() => ("Ask", p.asks()),
        State::Error if !p.msg.is_empty() => ("Failed", p.msg.clone()),
        State::Error => ("Failed", p.does()),
        State::Done if !p.said.is_empty() => ("Said", p.said.clone()),
        State::Behind => ("Runs", still_runs(p, crate::data::sessions::now())),
        State::Running if p.quiet_at.is_some() => {
            let still = p.quiet_at.map_or(0, |t| crate::data::sessions::now().saturating_sub(t));
            ("Quiet", format!("nothing new for {}", fmt_age(still)))
        }
        _ => (p.kind, p.doing.clone()),
    }
}

/// What the agent does at this moment, by the word of its sign ([`crate::theme::ACTS`]), for its row and the part over the
/// list. Behind a turn it is the newest of what still runs. Empty for an agent that waits or rests.
fn act(p: &Pane) -> &'static str {
    use crate::behind::Kind;
    match p.state {
        _ if p.ended => "",
        State::Running if !p.commands.is_empty() => "Run",
        State::Running if helped(p) => "Agent",
        State::Running if p.doing_runs => p.kind,
        State::Running => "Thinks",
        State::Behind => match p.behind.first().map(|b| b.kind) {
            Some(Kind::Shell) => crate::theme::BACKGROUND,
            Some(Kind::Agent | Kind::Child | Kind::Call | Kind::Teammate) => "Agent",
            _ => "",
        },
        _ => "",
    }
}

/// Whether its subagents work and the agent itself does nothing else.
fn helped(p: &Pane) -> bool {
    p.subs_running() > 0 && (!p.doing_runs || p.kind == "Agent")
}

/// [`doing`], or the state's word where the agent does nothing or nothing is known of it yet.
fn tile_says(p: &Pane) -> (&'static str, String) {
    match doing(p) {
        _ if p.ended || p.state == State::Unknown => ("", pane_word(p).to_string()),
        ("", text) if text.is_empty() => ("", pane_word(p).to_string()),
        says => says,
    }
}

/// [`doing`] on one line.
pub(crate) fn does(p: &Pane) -> String {
    let (kind, text) = doing(p);
    words::line(kind, &text)
}

/// The least rows of its screen with which a tile wraps a long line.
const WRAP_MIN: u16 = 5;

/// The word an ended agent shows where the doing line goes.
const ENDED: &str = "ended";

#[allow(clippy::too_many_arguments)]
fn tile(f: &mut Frame, cell: Rect, p: &Pane, pv: Option<Option<&str>>, focused: bool, now: u64, full: bool, th: &Theme) {
    // ratatui caches layouts, so the grid is re-split every frame; a tile too
    // small for a border and one content row is skipped rather than drawn torn.
    if cell.width < 8 || cell.height < 3 {
        return;
    }
    let g = &th.g;
    let (gl, gl_c) = glyph(th, p, now);
    let (rv, rv_c) = if p.review.is_empty() {
        ("", th.meta)
    } else {
        th.review_mark(&p.review)
    };

    // the lit one is told by the color of the lit row, whatever it does (#3281)
    let border_c = if focused {
        th.accent
    } else if urgent(p) {
        th.needs
    } else {
        th.meta
    };

    let inner_w = cell.width.saturating_sub(2) as usize;
    let n = digit(p);
    let panel = panel_mark(p, th);
    let panel_w = panel.as_ref().map_or(0, |m| m.content.width() + 1);
    let fixed = 1 + n.width() + 1 + gl.width() + rv.width() + 1 + panel_w;
    let here = if p.here { vec![here_mark(th), Span::raw(" ")] } else { vec![] };
    let title_w = inner_w.saturating_sub(fixed + 1 + here.iter().map(Span::width).sum::<usize>());

    let title_c = if dimmed(p) { th.meta } else { th.value };
    let mut top = vec![
        // the selection is the mark, the name and the thick border, so it survives NO_COLOR (D17)
        chrome::lit(th, focused),
        Span::styled(n, Style::new().fg(th.meta)),
        Span::raw(" "),
        Span::styled(
            gl,
            (if calls(p, now) { th.dim(gl_c) } else { Style::new().fg(gl_c) }).add_modifier(if urgent(p) {
                Modifier::BOLD
            } else {
                Modifier::empty()
            }),
        ),
        Span::styled(rv, Style::new().fg(rv_c)),
        Span::raw(" "),
    ];
    top.extend(panel.into_iter().flat_map(|m| [m, Span::raw(" ")]));
    if title_w > 0 {
        top.extend(label_spans(tile_label(p, g, title_w), focused, Style::new().fg(title_c), th));
        top.push(Span::raw(" "));
    }
    top.extend(here);

    // no key hints on the frame: the footer is the board's one key bar (D19)
    let mut block = Block::bordered()
        .border_set(if focused { g.thick } else { g.plain })
        .border_style(Style::new().fg(border_c))
        .title(Line::from(top));
    // #1330 A2, #1600: the bottom border holds nothing else, so nothing above moves for it
    if let Some(foot) = tile_foot(p, th, (cell.width as usize).saturating_sub(4)) {
        block = block.title_bottom(foot.right_aligned());
    }
    let inner = block.inner(cell);
    f.render_widget(block, cell);
    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let hdr = (if full { 2u16 } else { 1 }).min(inner.height);
    let [hd, body] = Layout::vertical([Constraint::Length(hdr), Constraint::Min(0)]).areas(inner);
    f.render_widget(Paragraph::new(head_lines(p, inner.width as usize, hdr as usize, th)), hd);

    // the screen rules (#354, #284): the newest rows, the last on
    // the bottom row, and a long line wrapped, but cut in few rows and on an agent that waits,
    // so that the choices of its question keep their first one. A failed capture says
    // so, never a blank body, or a gone pane and a quiet one look the same.
    if pv.is_none() {
        return;
    }
    let screen = screen_lines(
        pv,
        body.height as usize,
        body.width as usize,
        body.height >= WRAP_MIN && p.state != State::NeedsInput,
        th,
    );
    let mut para = Paragraph::new(screen);
    if dimmed(p) {
        // expressed twice: a terminal that ignores DIM still gets the meta title
        para = para.style(Style::new().add_modifier(Modifier::DIM));
    }
    f.render_widget(para, body);
}

/// The card's bottom border: the account and its allowance, then the model and the context, each whole in `w` or
/// not at all (#1330 A2, #1600, #1601). What does not fit goes in this order: when a limit that is not low
/// resets, the model and the context, that limit, the less full one of two low ones and the word `ahead`, the end of the account's
/// name. With no low limit the context alone is last. A low window is drawn in the warning
/// colour, and the rest in the meta one (#1602). #2673: a tile that shows the spent notice
/// ([`spent_shown`]) tries the account and the notice without the allowance, then the notice
/// alone, before the context alone.
fn tile_foot(p: &Pane, th: &Theme, w: usize) -> Option<Line<'static>> {
    let g = &th.g;
    let sep = format!(" {} ", g.dot);
    let ctx = ctx_text(p, g).map(|c| vec![(c, Tone::Calm)]);
    let with_ctx = |say| acct_parts(p, g, say).zip(ctx.clone()).map(|(a, c)| [a, c].concat());
    let cells = |ps: &Vec<(String, Tone)>| ps.iter().map(|(s, _)| s.width()).sum::<usize>() + sep.width() * ps.len().saturating_sub(1) + 2;
    let fits = |ps: &Vec<(String, Tone)>| cells(ps) <= w;
    let low = p.allow.is_some_and(|a| [a.five, a.week].into_iter().flatten().any(|w| w.low()));
    // the last step before the limits go: the name gives its cells, and then itself
    let fullest = acct_parts(p, g, Limits::Fullest).filter(|_| low).map(|mut ps| {
        let over = cells(&ps).saturating_sub(w);
        if let Some(name) = p.account.as_ref().filter(|_| over > 0) {
            let name = crate::data::accounts::shown(name);
            match name.width().checked_sub(over).filter(|&n| n >= 3) {
                Some(n) => ps[0].0 = g.trunc(&name, n),
                None => drop(ps.remove(0)),
            }
        }
        ps
    });
    let accts = [
        with_ctx(Limits::All),
        with_ctx(Limits::CalmNoTime),
        acct_parts(p, g, Limits::All),
        acct_parts(p, g, Limits::CalmNoTime),
        acct_parts(p, g, Limits::Low).filter(|_| low),
    ];
    let spent = spent_shown(p).then(|| vec![(spent_tile(g), Tone::Low)]);
    let named = spent
        .clone()
        .map(|s| account(p).into_iter().map(|n| (n, Tone::Calm)).chain(s).collect::<Vec<_>>());
    let parts = accts.into_iter().chain([named, fullest, spent, ctx]).flatten().find(fits)?;
    let meta = Style::new().fg(th.meta);
    let mut spans = vec![Span::styled(" ", meta)];
    for (i, (s, tone)) in parts.into_iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled(sep.clone(), meta));
        }
        spans.push(Span::styled(
            s,
            match tone {
                Tone::Calm => meta,
                Tone::Low => Style::new().fg(th.limit(0, true)),
                Tone::UsedUp => Style::new().fg(th.limit(100, true)),
            },
        ));
    }
    spans.push(Span::styled(" ", meta));
    Some(Line::from(spans))
}

/// #1601: the pane's account name, then the spent notice while auto mode leaves the pane there
/// (#2673, [`spent_tile`], [`spent_shown`]), then its allowance (#1600), each part with its tone,
/// the notice's the one of a low limit; `None` with neither.
fn acct_parts(p: &Pane, g: &Glyphs, say: Limits) -> Option<Vec<(String, Tone)>> {
    let name = account(p).into_iter().map(|n| (n, Tone::Calm));
    let spent = spent_shown(p).then(|| (spent_tile(g), Tone::Low));
    let parts: Vec<(String, Tone)> = name.chain(spent).chain(p.allow.iter().flat_map(|a| allow_parts(a, say))).collect();
    (!parts.is_empty()).then_some(parts)
}

/// #2673: whether the pane shows the spent notice: auto mode left its claude on its closed account
/// (`Pane::spent`), and `m` is offered on it ([`switchable`]), so a pane that runs a turn shows
/// none. The tile's and the list row's one test.
fn spent_shown(p: &Pane) -> bool {
    p.spent && switchable(p)
}

/// #2673: the spent notice's word, the owner's (2026-12-24): the list row's, and the start of the
/// tile's ([`spent_tile`]). No tab word. The one place these words live.
const SPENT_WORD: &str = "spent";

/// #2673: the tile's spent notice, `spent · m switches`: auto mode left the claude on its closed
/// account, as unsent or queued text may be lost or its turn ended in an error (#2838), and
/// `m` switches it, asking first before a restart that could lose either.
fn spent_tile(g: &Glyphs) -> String {
    format!("{SPENT_WORD} {} m switches", g.dot)
}

/// #1330 A2: `opus · 84k`, the model cut at 12 columns and the context floored to
/// thousands (raw under 1000); `None` with no usage.
fn ctx_text(p: &Pane, g: &Glyphs) -> Option<String> {
    let n = p.ctx?;
    let n = if n < 1000 { n.to_string() } else { format!("{}k", n / 1000) };
    Some(if p.model.is_empty() {
        n
    } else {
        format!("{} {} {n}", g.trunc(&p.model, 12), g.dot)
    })
}

/// A reading this old says its age on the card (#1600). The status line runs at each
/// answer, so an older reading is a quiet agent's, and its account may have moved since.
pub(crate) const AGED: u64 = 5 * 60;

/// How a part of the bottom border is drawn: a limit as [`Theme::limit`] has it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Tone {
    Calm,
    Low,
    UsedUp,
}

/// How much [`allow_parts`] says, the most first. A limit that is low ([`Window::low`](crate::data::Window::low))
/// always has its reset.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Limits {
    All,
    /// not when a limit resets that is not low
    CalmNoTime,
    /// the low ones alone, and not how old the reading is
    Low,
    /// of the low ones the fullest, and not that it is ahead
    Fullest,
}

/// #1600: `5h 92% used, resets in 48m` and `7d 55%, resets in 3d`, what is used of each open window and when it
/// resets, with "used" once, the weekly one with `ahead` when it runs ahead of its pace (#1602), and
/// `12m ago` last once the reading is [`AGED`] old. Each part has its tone.
pub(crate) fn allow_parts(a: &Allowance, say: Limits) -> Vec<(String, Tone)> {
    let mut used = " used";
    let mut parts = vec![];
    let some = matches!(say, Limits::Low | Limits::Fullest);
    let mut windows = vec![("5h", a.five), ("7d", a.week)];
    windows.retain(|(_, w)| w.is_some_and(|w| w.low() || !some));
    if say == Limits::Fullest {
        let most = windows.iter().filter_map(|(_, w)| w.map(|w| (w.used, w.left))).max();
        windows.retain(|(_, w)| w.map(|w| (w.used, w.left)) == most);
        windows.truncate(1);
    }
    for (label, w) in windows {
        let Some(w) = w else { continue };
        let mut s = format!("{label} {}%{}", w.used, std::mem::take(&mut used));
        if label == "7d" && w.out.is_some() && say != Limits::Fullest {
            s += ", ahead";
        }
        if w.low() || say == Limits::All {
            s += &w.left.map_or(String::new(), |l| format!(", resets in {}", fmt_dur(l)));
        }
        let tone = match w.low() {
            true if w.used == 100 => Tone::UsedUp,
            true => Tone::Low,
            false => Tone::Calm,
        };
        parts.push((s, tone));
    }
    if a.age >= AGED && !some {
        parts.push((format!("{} ago", fmt_age(a.age)), Tone::Calm));
    }
    parts
}

/// The kind and the text as in the list, and how long it has been so. What a waiting or failed agent says takes both
/// `rows`.
fn head_lines(p: &Pane, iw: usize, rows: usize, th: &Theme) -> Vec<Line<'static>> {
    let g = &th.g;
    let urgent = urgent(p);
    // idle has no age worth reading, as in the list
    let age = p.since.filter(|_| p.state != State::Unknown).map(fmt_age).unwrap_or_default();
    let rail = Span::styled(format!(" {age}"), Style::new().fg(th.meta));
    let (kind, text) = tile_says(p);
    let kind = if kind.is_empty() { String::new() } else { format!("{kind}  ") };
    let first_w = iw.saturating_sub(rail.width() + kind.width());
    let parts = fold(&text, first_w, iw, if urgent { rows } else { 1 }, g);
    let c = Style::new().fg(if dimmed(p) { th.meta } else { th.value });
    let mut out = vec![Line::from(vec![
        Span::styled(kind, Style::new().fg(th.meta)),
        Span::styled(pad(parts[0].clone(), first_w), c),
        rail,
    ])];
    out.extend(parts[1..].iter().map(|l| Line::styled(l.clone(), c)));
    if !urgent && rows > 1 && !p.said.is_empty() && p.state != State::Done {
        out.push(Line::from(Span::styled(g.trunc(&p.said, iw), Style::new().fg(th.quote))));
    }
    out
}

fn pad(mut s: String, w: usize) -> String {
    for _ in s.width()..w {
        s.push(' ');
    }
    s
}

/// Greedy fold of our own text across the header rows; the last row takes the
/// ellipsis. Safe because it is never arbitrary pane output.
fn fold(s: &str, first_w: usize, rest_w: usize, rows: usize, g: &Glyphs) -> Vec<String> {
    let words: Vec<&str> = s.split_whitespace().collect();
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut budget = first_w;
    let mut taken = 0;
    for (i, word) in words.iter().enumerate() {
        let want = if cur.is_empty() {
            word.width()
        } else {
            cur.width() + 1 + word.width()
        };
        if want > budget && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
            budget = rest_w;
            if out.len() == rows {
                break;
            }
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(word);
        taken = i + 1;
    }
    if out.len() < rows && !cur.is_empty() {
        out.push(cur);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    // a line that fits but leaves words behind still needs the marker, or the
    // reader cannot tell the question was cut
    let rest = words[taken.min(words.len())..].join(" ");
    if !rest.is_empty() {
        let last = out.len() - 1;
        out[last] = format!("{} {rest}", out[last]);
    }
    // every line, not just the last: a single token wider than its budget is
    // accepted whole above, and pad() cannot shrink it, so it would eat the rail
    for (i, l) in out.iter_mut().enumerate() {
        *l = g.trunc(l, if i == 0 { first_w } else { rest_w });
    }
    out
}

/// D16's second stage, over the last rows of the last good read. It names why the newest fetch gave no
/// panes, the tmux call it failed on (#2378) or a listing tmux cut at each read (#2718), or says
/// tmux is not answering while a read hangs with none failed. Only a failed call or a hang may
/// mean the server exited: tmux answered every read of a cut listing.
fn lost(f: &mut Frame, body: Rect, v: &View) {
    let cause = v.cause.map_or_else(|| "tmux is not answering".to_string(), ReadFail::to_string);
    let age = fmt_age(v.stale.unwrap_or(0));
    let read = match v.cause {
        _ if v.never => "No read has worked yet.".to_string(),
        Some(ReadFail::Listing(_)) => format!("The rows are from {age} ago."),
        _ => format!("The rows are from {age} ago. The server may have exited."),
    };
    let w = usize::from(body.width);
    let say = [cause, read].iter().flat_map(|t| wrap(t, w)).collect::<Vec<_>>();
    let (h, over) = (say.len() as u16, !v.panes.is_empty());
    let h = if over { (h + 1).min(body.height) } else { body.height };
    let at = Rect {
        y: body.bottom() - h,
        height: h,
        ..body
    };
    f.render_widget(Clear, at);
    let mut lines: Vec<Line> = if over { vec![Line::default()] } else { vec![] };
    lines.extend(say.into_iter().map(|l| Line::styled(l, Style::new().fg(v.th.needs))));
    f.render_widget(Paragraph::new(lines), at);
}

/// Drawn before the first fetch, which is slow enough that a black popup reads
/// as a hang.
pub fn loading(f: &mut Frame, area: Rect, th: &Theme) -> Drawn {
    if let Some(card) = chrome::small(f, area, th, LEAST) {
        return card;
    }
    let shell = Shell {
        title: Some((BOARD, chrome::Fact::NONE)),
        hints: vec![],
        count: String::new(),
    };
    let drawn = shell.draw(f, area, th);
    let say = format!("Reading the agents{}", th.g.ellipsis);
    let body = chrome::room(area).body;
    f.render_widget(Line::styled(say, Style::new().fg(th.meta)), body);
    drawn
}

/// A row of `?`: the key or the mark with what it says, and the style of a mark, none for a key.
type HelpRow = ((String, String), Option<Style>);

/// The `?` rows for the layout on screen (D2): what each sign means, then the key table by group.
pub fn help_rows(th: &Theme, list: bool, go: Option<&(String, String)>) -> Vec<HelpRow> {
    let g = &th.g;
    let head = |t: &str| (String::new(), t.to_string());
    let signs = legend(th, list).into_iter();
    let signs = signs.map(|(k, v)| ((k.content.trim().to_string(), v.to_string()), Some(k.style)));
    let mut out = vec![];
    for (grp, title) in [(Grp::Move, "move"), (Grp::Act, "act on the selected agent"), (Grp::View, "view")] {
        out.push((String::new(), String::new()));
        out.push(head(title));
        out.extend(
            KEYS.iter()
                .filter(|k| k.grp == grp && k.on.shown(list))
                .map(|k| (names(g, k.keys), k.desc.to_string())),
        );
        if grp == Grp::Act {
            out.extend(EXTRAS.iter().map(|e| (e.key.to_string(), e.help.to_string())));
        }
    }
    if list {
        // a text field: these keys are its own, and every printable key is text (D14)
        out.push((String::new(), String::new()));
        out.push(head("in the find field (/)"));
        out.extend(
            [
                ("letters", "type, q and every act key included"),
                ("↑ ↓ ^N ^P", "move"),
                ("⇥ ⇧⇥", "next / previous agent"),
                ("⌫", "edit"),
                ("^U", "clear the text"),
                ("Enter", "keep the filter, close the field"),
                ("esc", "clear the filter, close the field"),
                ("F1", "this help"),
                ("^C", "close the board"),
            ]
            .map(|(k, v)| (names(g, k).replace('⌫', g.key_bksp), v.to_string())),
        );
    }
    if let Some((prefix, key)) = go {
        out.push((String::new(), String::new()));
        out.push(head(&format!("from any pane, after {prefix}")));
        out.push((format!("{key} 2 5"), "open window 5 of session 2".into()));
        out.push((format!("{key} 2"), "open session 2".into()));
    }
    let title = head(if list { "signs" } else { "on a tile" });
    let keys = out.into_iter().map(|row| (row, None));
    std::iter::once((title, None)).chain(signs).chain(keys).collect()
}

/// What each mark of a row, or of a tile without `list`, means, for [`help_rows`]. Each mark comes from what draws it there,
/// with its color.
fn legend(th: &Theme, list: bool) -> Vec<(Span<'static>, &'static str)> {
    let mark = |(mark, color): (&'static str, _)| Span::styled(mark, Style::new().fg(color));
    let state = |s| (mark(th.glyph(s)), state_word(s));
    let mut all = vec![
        state(State::NeedsInput),
        state(State::Error),
        state(State::Running),
        (mark(th.sign(State::Behind, None)), "the turn ended and something still runs"),
        (
            mark(th.sign(State::Behind, Some(SINCE[0]))),
            "the same, and the agent is quiet for 3 hours or more. It blinks gently until you open the pane",
        ),
        (
            mark(th.sign(State::Behind, Some(SINCE[1]))),
            "the same for 5 hours or more. It blinks like the ! until you open the pane, in the tabs and borders too",
        ),
        state(State::Done),
        (
            Span::styled(th.g.done, Style::new().fg(th.running)),
            "in green: done for 5 hours or more, and you have not seen its answer",
        ),
        state(State::Unknown),
        // the tabs alone show it
        (
            Span::styled("82%", Style::new().fg(th.error)),
            "in a tab: the agent's context is that full, from 80%",
        ),
        (Span::styled(th.g.ended, Style::new().fg(th.meta)), "ended"),
        (mark(th.review_mark("pending")), "changes for you to review"),
    ];
    if !list {
        let open = Pane {
            panel: "open".into(),
            ..Default::default()
        };
        all.push((
            mark(th.review_mark("sent")),
            "it has your review. If it's still in its box, press Enter",
        ));
        all.extend(panel_mark(&open, th).map(|m| (m, "a panel is open. ? means that it asks you something")));
    }
    all.push((here_mark(th), "where you are, the pane you opened the board from"));
    if list {
        let sign = |s: String| Span::styled(s, Style::new().fg(th.meta));
        all.extend(crate::theme::ACTS.iter().map(|a| (sign(th.g.sign(a).into()), a.means)));
        all.push((
            Span::styled(format!("{}2", th.g.mail), Style::new().fg(th.behind)),
            "2 messages of other agents wait for it. The part over the list says what brings them",
        ));
        all.push((
            Span::styled(format!("{} web", th.g.dot), Style::new().fg(th.meta)),
            "behind a name: the project, when two have the same name",
        ));
        all.push((
            Span::styled("account ?", Style::new().fg(th.meta)),
            "cockpit can't tell which account pays. i says why",
        ));
        all.push((
            Span::styled("wk/", Style::new().fg(th.meta)),
            "a worktree, a second folder of the project",
        ));
    }
    all.push((
        age(300, th),
        "on a row: how long the turn runs, or since it ended or newer work began. In the frame and in i: the command's own time",
    ));
    all.extend([
        (
            chrome::lit(th, true),
            if list { "the row you are on" } else { "the tile you are on" },
        ),
        (not_updated(th), "tmux does not answer, so what you see is old"),
    ]);
    all
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Act {
    Left,
    Right,
    Up,
    Down,
    Next,
    Prev,
    Tile(u8),
    First,
    Last,
    NextNeeds,
    PageUp,
    PageDown,
    Jump,
    Ask,
    Review,
    Panel,
    Info,
    Help,
    Refresh,
    Quit,
    NextSess,
    PrevSess,
    Layout,
    /// `L`: the layout saves, `cockpit-board` running `tm -r` (#1691 task 5)
    Layouts,
    /// `/`: open the find field (D7)
    Find,
    /// one of [`EXTRAS`], by its key
    Extra(char),
    /// `d`: show or hide the agents that are done (#3281)
    Done,
    /// `w`: show or hide the agent's screen (#3281)
    Live,
    /// `s`, and `S` for all: you have seen the answer of a finished agent (#3482)
    Seen,
    AllSeen,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Grp {
    Move,
    Act,
    View,
}

/// Which layout a key row belongs to (D2).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum On {
    Both,
    List,
    Tiles,
}

impl On {
    pub fn shown(self, list: bool) -> bool {
        match self {
            On::Both => true,
            On::List => list,
            On::Tiles => !list,
        }
    }
}

pub struct Key {
    pub keys: &'static str,
    pub desc: &'static str,
    pub grp: Grp,
    pub acts: &'static [Act],
    /// the footer's verb; empty keeps the key out of it
    pub hint: &'static str,
    pub on: On,
}

/// One table feeds `action`, the footer and the `?` help, so none can drift.
/// Its order is the footer's priority.
pub const KEYS: &[Key] = &[
    Key {
        keys: "h l  ← →",
        desc: "column",
        grp: Grp::Move,
        acts: &[Act::Left, Act::Right],
        hint: "",
        on: On::Tiles,
    },
    Key {
        keys: "j k  ↑ ↓",
        desc: "row",
        grp: Grp::Move,
        acts: &[Act::Up, Act::Down],
        hint: "",
        on: On::Tiles,
    },
    Key {
        keys: "j k  ↑ ↓",
        desc: "row, or scroll in all details (i)",
        grp: Grp::Move,
        acts: &[Act::Up, Act::Down],
        hint: "",
        on: On::List,
    },
    Key {
        keys: "⇥ ⇧⇥",
        desc: "next / previous agent",
        grp: Grp::Move,
        acts: &[Act::Next, Act::Prev],
        hint: "",
        on: On::Both,
    },
    Key {
        keys: "⇥",
        desc: "with the agent's screen open: write it a message, or answer it",
        grp: Grp::Act,
        acts: &[Act::Next],
        hint: "",
        on: On::List,
    },
    Key {
        keys: "1-9",
        desc: "tile by number",
        grp: Grp::Move,
        acts: &[Act::Tile(0)],
        hint: "",
        on: On::Tiles,
    },
    Key {
        keys: "1-9",
        desc: "the agent on that row, counted from the first one in sight",
        grp: Grp::Move,
        acts: &[Act::Tile(0)],
        hint: "",
        on: On::List,
    },
    Key {
        keys: "g G",
        desc: "first / last",
        grp: Grp::Move,
        acts: &[Act::First, Act::Last],
        hint: "",
        on: On::Both,
    },
    Key {
        keys: "u",
        desc: "next one that waits for you",
        grp: Grp::Move,
        acts: &[Act::NextNeeds],
        hint: "",
        on: On::Both,
    },
    Key {
        keys: "[ ]",
        desc: "page",
        grp: Grp::Move,
        acts: &[Act::PageUp, Act::PageDown],
        hint: "",
        on: On::Tiles,
    },
    Key {
        keys: "[ ]",
        desc: "scroll a screenful",
        grp: Grp::Move,
        acts: &[Act::PageUp, Act::PageDown],
        hint: "",
        on: On::List,
    },
    Key {
        keys: "Enter",
        desc: "open this pane, close the board",
        grp: Grp::Act,
        acts: &[Act::Jump],
        hint: "open",
        on: On::Both,
    },
    Key {
        keys: "a",
        desc: "answer / ask this agent",
        grp: Grp::Act,
        acts: &[Act::Ask],
        hint: "",
        on: On::Both,
    },
    Key {
        keys: "r",
        desc: "review its diff",
        grp: Grp::Act,
        acts: &[Act::Review],
        hint: "",
        on: On::Both,
    },
    Key {
        keys: "f",
        desc: "panel for this pane",
        grp: Grp::Act,
        acts: &[Act::Panel],
        hint: "panel",
        on: On::Both,
    },
    Key {
        keys: "i",
        desc: "info for this pane",
        grp: Grp::Act,
        acts: &[Act::Info],
        hint: "info",
        on: On::Tiles,
    },
    Key {
        keys: "i",
        desc: "all details of the agent, with each subagent",
        grp: Grp::Act,
        acts: &[Act::Info],
        hint: "",
        on: On::List,
    },
    Key {
        keys: "d",
        desc: "show / hide the agents that are done",
        grp: Grp::View,
        acts: &[Act::Done],
        hint: "",
        on: On::List,
    },
    Key {
        keys: "w",
        desc: "show / hide the agent's screen",
        grp: Grp::View,
        acts: &[Act::Live],
        hint: "",
        on: On::List,
    },
    Key {
        keys: "s",
        desc: "mark this finished agent as seen",
        grp: Grp::Act,
        acts: &[Act::Seen],
        hint: "",
        on: On::Both,
    },
    Key {
        keys: "S",
        desc: "mark all finished agents as seen",
        grp: Grp::Act,
        acts: &[Act::AllSeen],
        hint: "",
        on: On::Both,
    },
    Key {
        keys: "n p",
        desc: "next / previous session",
        grp: Grp::Move,
        acts: &[Act::NextSess, Act::PrevSess],
        hint: "",
        on: On::List,
    },
    Key {
        keys: "/",
        desc: "find: filter the list as you type",
        grp: Grp::Move,
        acts: &[Act::Find],
        hint: "",
        on: On::List,
    },
    Key {
        keys: "?",
        desc: "this help",
        grp: Grp::View,
        acts: &[Act::Help],
        hint: "keys",
        on: On::Both,
    },
    Key {
        keys: "v",
        desc: "tiles / list",
        grp: Grp::View,
        acts: &[Act::Layout],
        hint: "",
        on: On::Both,
    },
    Key {
        keys: "^L",
        desc: "sort again",
        grp: Grp::View,
        acts: &[Act::Refresh],
        hint: "",
        on: On::Both,
    },
    Key {
        keys: "L",
        desc: "the layout saves: restore one, or save now",
        grp: Grp::View,
        acts: &[Act::Layouts],
        hint: "",
        on: On::Both,
    },
    Key {
        keys: "q esc ^C",
        desc: "close the board; esc clears a kept filter first",
        grp: Grp::View,
        acts: &[Act::Quit],
        hint: "close",
        on: On::Both,
    },
];

/// The key's act in the layout on screen.
pub fn action(k: KeyEvent, list: bool) -> Option<Act> {
    use KeyCode as C;
    if k.modifiers.contains(KeyModifiers::CONTROL) {
        return match k.code {
            C::Char('l') => Some(Act::Refresh),
            C::Char('c') => Some(Act::Quit),
            _ => None,
        };
    }
    Some(match k.code {
        C::Char('n') if list => Act::NextSess,
        C::Char('p') if list => Act::PrevSess,
        C::Char('/') if list => Act::Find,
        C::Char('d') if list => Act::Done,
        C::Char('w') if list => Act::Live,
        C::Char('h') | C::Left if !list => Act::Left,
        C::Char('l') | C::Right if !list => Act::Right,
        C::Char('k') | C::Up => Act::Up,
        C::Char('j') | C::Down => Act::Down,
        C::Tab => Act::Next,
        C::BackTab => Act::Prev,
        C::Char(c @ '1'..='9') => Act::Tile(c as u8 - b'0'),
        C::Char('g') => Act::First,
        C::Char('G') => Act::Last,
        C::Char('u') => Act::NextNeeds,
        C::Char('[') | C::PageUp => Act::PageUp,
        C::Char(']') | C::PageDown => Act::PageDown,
        C::Enter => Act::Jump,
        C::Char('a') => Act::Ask,
        C::Char('r') => Act::Review,
        C::Char('f') => Act::Panel,
        C::Char('i') => Act::Info,
        C::Char('v') => Act::Layout,
        C::Char('L') => Act::Layouts,
        C::Char('s') => Act::Seen,
        C::Char('S') => Act::AllSeen,
        C::Char('?') => Act::Help,
        C::Char('q') | C::Esc => Act::Quit,
        C::Char(c) if extra(c).is_some() => Act::Extra(c),
        _ => return None,
    })
}

/// Move the selection and pull the viewport after it. Index arithmetic, never
/// a neighbour graph: the grid is uniform except for a short last row.
pub fn moved(a: Act, sel: usize, n: usize, g: &Grid, top: usize, ps: &[Pane]) -> (usize, usize) {
    let Some(last) = n.checked_sub(1) else { return (sel, top) };
    let sel = match a {
        // a column move, not a reading-order move: that is what tab is for
        Act::Left if sel.is_multiple_of(g.cols) => sel,
        Act::Left => sel - 1,
        Act::Right if sel % g.cols == g.cols - 1 => sel,
        Act::Right => (sel + 1).min(last),
        Act::Up => sel.saturating_sub(g.cols),
        Act::Down => (sel + g.cols).min(last),
        Act::Next => (sel + 1) % n,
        Act::Prev => (sel + n - 1) % n,
        Act::First => 0,
        Act::Last => last,
        Act::Tile(t) => ps.iter().position(|p| p.num == t).unwrap_or(sel),
        Act::NextNeeds => (1..=n).map(|d| (sel + d) % n).find(|&k| needs(&ps[k])).unwrap_or(sel),
        Act::PageUp => sel.saturating_sub(g.cols * g.rows_shown),
        Act::PageDown => (sel + g.cols * g.rows_shown).min(last),
        _ => sel,
    };
    let top = match a {
        // a literal screenful, stopping on the last row rather than the last
        // full page, so a lone last tile keeps its normal size
        Act::PageUp => top.saturating_sub(g.rows_shown),
        Act::PageDown => (top + g.rows_shown).min(g.rows.saturating_sub(1)),
        _ => top,
    };
    (sel, follow(sel, top, g))
}

/// Pull the viewport to the selection. Also runs every tick: the terminal can
/// shrink between frames and leave the focused tile off-screen.
fn follow(sel: usize, top: usize, g: &Grid) -> usize {
    let row = sel / g.cols;
    if row < top {
        row
    } else if row >= top + g.rows_shown {
        row + 1 - g.rows_shown
    } else {
        top
    }
}

/// A wheel notch on the tiles: one row of them, and the selection stays on screen.
fn wheel(down: bool, sel: usize, n: usize, g: &Grid, top: usize) -> (usize, usize) {
    let top = if down {
        (top + 1).min(g.rows.saturating_sub(g.rows_shown))
    } else {
        top.saturating_sub(1)
    };
    let row = (sel / g.cols).clamp(top, top + g.rows_shown - 1);
    ((row * g.cols + sel % g.cols).min(n.saturating_sub(1)), top)
}

/// Clamp the selection and viewport to a pane count; the worker and the key
/// loop both call it, so they agree on which tiles are visible.
fn fit(area: Rect, n: usize, sel: usize, top: usize) -> (usize, usize, Grid) {
    let sel = sel.min(n.saturating_sub(1));
    let g = grid(area, n);
    // the same ceiling moved() pages to, or `]` snaps back within a second
    (sel, follow(sel, top.min(g.rows.saturating_sub(1)), &g), g)
}

// ------------------------------------------------ the list (D1, D3-D6)

/// The tmux session a pane lives in: `wher` is `session:window`, and a
/// session name never holds a `:` (tmux swaps it for `_`).
pub fn session(p: &Pane) -> &str {
    p.wher.rsplit_once(':').map_or(p.wher.as_str(), |(s, _)| s)
}

fn window(p: &Pane) -> &str {
    p.wher.rsplit_once(':').map_or("", |(_, w)| w)
}

/// `!` and `✕`. An ended agent is neither, whatever it was left with (#301).
fn urgent(p: &Pane) -> bool {
    matches!(p.state, State::NeedsInput | State::Error) && !p.ended
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    /// #3281: the line that counts the agents that are done, which no key selects
    Rest,
    /// the empty line over a part, where the list has room for one
    Gap,
    /// an index into the panes
    Agent(usize),
}

/// The agent's row nearest `r`: the first one from there on, else the last one before it. `None` when the list
/// has no agent, as when all are done and hidden.
fn near(rows: &[Row], r: usize) -> Option<usize> {
    let r = r.min(rows.len().saturating_sub(1));
    let agent = |k: &usize| matches!(rows.get(*k), Some(Row::Agent(_)));
    (r..rows.len()).find(agent).or_else(|| (0..r).rev().find(agent))
}

/// The rows on screen: `top..last` of the list. One that goes on above or below has a line there that says so
/// ([`beyond`]), in place of a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shown {
    pub top: usize,
    pub last: usize,
}

impl Shown {
    /// The view of `room` rows from `top`, under the line at its top where it has one. A list lower than [`EDGES_MIN`] has one
    /// line for both ends, at its foot until its last row is in sight, and one of a single row has none.
    fn at(rows: &[Row], top: usize, room: usize) -> Shown {
        let left = rows.len().saturating_sub(top);
        if room < EDGES_MIN {
            let h = room - usize::from(room > 1 && rows.len() > room);
            return Shown {
                top,
                last: top + left.min(h),
            };
        }
        let h = room - usize::from(top > 0);
        let mut last = top + left.min(h);
        if left > h {
            last -= 1;
        }
        Shown { top, last }
    }

    /// Whether the list, `len` rows long, has a line at its top and at its foot in `room` rows.
    fn edges(&self, len: usize, room: usize) -> (bool, bool) {
        let (up, down) = (self.top > 0, self.last < len);
        (room > 1 && up && (room >= EDGES_MIN || !down), room > 1 && down)
    }

    /// The lines at its top and at its foot, where it has them: `beyond` gets their arrow and the rows of the list that lie there.
    fn lines(&self, rows: &[Row], room: usize, th: &Theme, beyond: impl Fn(&str, &[Row]) -> Line<'static>) -> [Option<Line<'static>>; 2] {
        let (up, down, both) = if th.g.ascii { ("^", "v", "^ v") } else { ("↑", "↓", "↑ ↓") };
        let (over, under) = self.edges(rows.len(), room);
        let (above, below) = (&rows[..self.top], &rows[self.last..]);
        let foot = || match self.one(rows.len(), room) {
            true => beyond(both, &[above, below].concat()),
            false => beyond(down, below),
        };
        [over.then(|| beyond(up, above)), under.then(foot)]
    }

    /// Whether the line at the foot speaks for both ends.
    fn one(&self, len: usize, room: usize) -> bool {
        let (over, under) = self.edges(len, room);
        under && !over && self.top > 0
    }

    /// [`Shown::at`] the row of the list nearest `top`, never past the top that shows the last row.
    fn from(rows: &[Row], top: usize, room: usize) -> Shown {
        let edge = usize::from(room > 1);
        let end = if rows.len() <= room { 0 } else { rows.len() - (room - edge) };
        let top = top.min(end);
        // the first row takes the room of the line that would say it is there, so it stays unless that shows more
        let (at, whole) = (Shown::at(rows, top, room), Shown::at(rows, 0, room));
        if top == 1 && whole.last >= at.last { whole } else { at }
    }

    /// The view nearest `top` with the agent on row `r`, whole.
    pub fn with(rows: &[Row], top: usize, r: usize, room: usize) -> Shown {
        let mut at = Shown::from(rows, top.min(r), room);
        while !at.has(r) && at.top < r {
            let next = at.top + 1;
            at = Shown::at(rows, next, room);
        }
        at
    }

    /// Whether row `r` is in sight.
    fn has(&self, r: usize) -> bool {
        (self.top..self.last).contains(&r)
    }

    /// A screenful on, with the last agent of this one still in sight.
    fn page(&self, rows: &[Row], down: bool, room: usize) -> Shown {
        if down {
            let keep = Shown::from(rows, self.last.saturating_sub(1), room);
            return if keep.top > self.top {
                keep
            } else {
                Shown::from(rows, self.last, room)
            };
        }
        let keep = near(rows, self.top);
        let up = (0..self.top)
            .map(|t| Shown::from(rows, t, room))
            .find(|at| at.top < self.top && keep.is_some_and(|k| at.has(k)));
        up.unwrap_or_else(|| Shown::from(rows, self.top.saturating_sub(1), room))
    }

    /// The agent's row nearest `r` of those in sight, so a scroll moves the selection and the selection does not move
    /// the list back.
    fn nearest(&self, rows: &[Row], r: usize) -> Option<usize> {
        (self.top..self.last)
            .filter(|&k| matches!(rows[k], Row::Agent(_)) && self.has(k))
            .min_by_key(|k| k.abs_diff(r))
            .or_else(|| near(rows, self.top))
    }
}

/// The least rows of a list that can say at each end what is beyond: both lines, and two rows between.
const EDGES_MIN: usize = 4;

/// The row that a tap on the line at the top or at the foot of the list has: [`Nav::tap`] scrolls there.
pub const ABOVE: usize = usize::MAX - 1;
pub const BELOW: usize = usize::MAX;

// ------------------------------------------------ find (D7, D21)

/// The word find reads for a state, the one the legend uses. An ended
/// agent's is `ended` (#301), which `find_match` reads instead.
pub fn state_word(s: State) -> &'static str {
    match s {
        State::NeedsInput => WAITS_FOR_YOU,
        State::Error => "failed",
        State::Running => "works",
        State::Behind => "still running",
        State::Done => "done",
        State::Unknown => "idle",
    }
}

/// #2976: what the board and the info screen say for another agent than Claude Code, whose state no
/// hook tells.
pub const NO_STATE: &str = "no known state";

/// The state word of agent `p`: [`ENDED`], [`NO_STATE`] or [`state_word`]'s.
pub(crate) fn pane_word(p: &Pane) -> &'static str {
    match p.state {
        _ if p.ended => ENDED,
        State::Unknown if p.other => NO_STATE,
        s => state_word(s),
    }
}

/// D7: every space-separated term is a substring, ignoring case, of one of
/// the session, the window index, the window name, the title, the bound job a
/// viewer row draws in its place (#460), the pane's name (#1409), its project, folder and worktree
/// (#3064), the text its row shows, the message or doing line, or a subagent's type or description (#313). An empty
/// filter matches everything.
pub fn find_match(p: &Pane, filter: &str) -> bool {
    let (word, row) = (pane_word(p), format!("{}\n{}", does(p), p.desc));
    // #313: and its subagents' types and descriptions
    let subs: Vec<&str> = p.subs.iter().flat_map(|s| [s.ty.as_str(), s.desc.as_str()]).collect();
    let subs = subs.join("\n");
    let (project, folder) = place_of(p);
    let fields = [
        session(p),
        window(p),
        &p.name,
        &p.title,
        &p.job,
        &p.role,
        &project,
        &folder,
        facts::worktree(&p.loc),
        &row,
        &p.msg,
        &p.doing,
        &subs,
    ];
    // one line per field: a term holds no newline, so it never spans two
    let hay = fields.join("\n").to_lowercase();
    // #2876: subagents not read yet may hold any term, so their agent stays shown
    filter
        .to_lowercase()
        .split_whitespace()
        .all(|t| hay.contains(t) || word.split(' ').any(|w| w.starts_with(t)) || p.subs_unread.is_some())
}

/// The longest filter the field takes; a `filter` line holds it whole.
const FILTER_MAX: usize = 200;

/// The rows on the list (#3281): the agents of `ps` that `filter` keeps, in their order, with a gap between two parts. The one
/// you came from has its own row over the done line, also when it is done. Those
/// that are done have one line that counts them, and show below it with `done`, or where a filter finds them.
pub fn rows(ps: &[Pane], filter: &str, done: bool) -> Vec<Row> {
    let mut out = vec![];
    for part in [Part::Needs, Part::Running, Part::Behind, Part::Here, Part::Done] {
        let its = |&i: &usize| ps[i].part == part && find_match(&ps[i], filter);
        let mut agents = (0..ps.len()).filter(its).map(Row::Agent).peekable();
        if agents.peek().is_none() {
            continue;
        }
        let under = part == Part::Done && ps.iter().any(|p| p.part == Part::Here && find_match(p, filter));
        if !out.is_empty() && !under {
            out.push(Row::Gap);
        }
        if part == Part::Done {
            out.push(Row::Rest);
        }
        if part != Part::Done || done || !filter.trim().is_empty() {
            out.extend(agents);
        }
    }
    out
}

/// What a key does in the find field (D7, D14): every printable key is text,
/// `q` and the registry's keys included; `esc` and `^C` replace `q`, and `F1`
/// replaces `?`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindKey {
    Type(char),
    /// `⌫`
    Back,
    /// `^U`
    Clear,
    /// `↑↓ ^N ^P ⇥ ⇧⇥`, as the list's own move
    Move(Act),
    /// `Enter`: close the field, keep the filter
    Keep,
    /// `esc`: close the field, clear the filter
    Cancel,
    /// `^C`: close the board
    Close,
    /// `F1`
    Help,
    /// `^L`
    Refresh,
}

pub fn find_key(k: KeyEvent) -> Option<FindKey> {
    use KeyCode as C;
    if k.modifiers.contains(KeyModifiers::CONTROL) {
        return match k.code {
            C::Char('c') => Some(FindKey::Close),
            C::Char('u') => Some(FindKey::Clear),
            C::Char('n') => Some(FindKey::Move(Act::Down)),
            C::Char('p') => Some(FindKey::Move(Act::Up)),
            C::Char('l') => Some(FindKey::Refresh),
            _ => None,
        };
    }
    if k.modifiers.contains(KeyModifiers::ALT) {
        return None;
    }
    Some(match k.code {
        C::Esc => FindKey::Cancel,
        C::Enter => FindKey::Keep,
        C::Backspace => FindKey::Back,
        C::Up => FindKey::Move(Act::Up),
        C::Down => FindKey::Move(Act::Down),
        C::Tab => FindKey::Move(Act::Next),
        C::BackTab => FindKey::Move(Act::Prev),
        C::F(1) => FindKey::Help,
        C::Char(c) if !c.is_control() => FindKey::Type(c),
        _ => return None,
    })
}

/// What is open over the board, one at a time: it is drawn in place of the board and takes keys
/// before it.
enum Overlay {
    /// The info screen (#252), boxed: it is several times the question window's size.
    Info(Box<crate::info::Screen>),
}

impl Overlay {
    fn render(&self, f: &mut Frame, area: Rect, th: &Theme) -> crate::chrome::Drawn {
        match self {
            Overlay::Info(s) => crate::info::render(f, area, th, s),
        }
    }

    /// The key's outcome: [`Step::Close`] closes the overlay, [`Step::Jump`] jumps to its pane.
    fn key(&mut self, th: &Theme, code: KeyCode, area: Rect) -> Step {
        match self {
            Overlay::Info(s) => match crate::info::key(s, th, code, area) {
                crate::info::Out::Stay => Step::Stay,
                crate::info::Out::Close => Step::Close,
            },
        }
    }
}

impl Nav {
    fn popup_of(&self, p: &Pane) -> Option<Popup> {
        let file = Popup::file_of(self.msg.files(), &p.id);
        Some(Popup::open(p.ask.clone()?, &p.id, &asker(p), p.ask_in.clone(), file))
    }

    /// A person goes to the question of agent `p`.
    fn answer(&mut self, p: &Pane) {
        if self.ask.as_ref().is_none_or(|a| a.pane != p.id) {
            self.ask = self.popup_of(p);
        }
        if let Some(a) = &mut self.ask {
            a.on = true;
        }
    }

    /// The person leaves the question. What the board's note is to say, when it had ended meanwhile.
    fn leave_ask(&mut self) -> Option<String> {
        let says = self.ask.as_mut()?.leave()?;
        self.ask = None;
        Some(says).filter(|s| !s.is_empty())
    }

    /// The box holds the question of the agent whose screen shows, if it asks one. True when that changed.
    fn follow_ask(&mut self, ps: &[Pane], list: bool) -> bool {
        // one that was sent stays until it is known what became of it
        if self.ask.as_ref().is_some_and(|a| a.on || a.sent()) {
            return false;
        }
        let p = self.watched(ps).filter(|p| list && self.live && needs(p) && p.ask.is_some());
        if self.ask.as_ref().map(|a| &a.pane) == p.map(|p| &p.id) {
            return false;
        }
        self.ask = p.and_then(|p| self.popup_of(p));
        true
    }
}

/// What `a` does on the agent `p` (#1506): on a ! whose snapshot holds its open ask, the popup
/// on that ask; on another ! (a tool's permission prompt, a subagent's ask, an unread
/// transcript), the jump; on an agent not waiting, the note.
#[derive(Debug, PartialEq)]
pub enum AskGo {
    Popup,
    Jump,
    NotWaiting,
}

/// Who asks, as the question window's title says it: the agent's name, or its title when it has none.
fn asker(p: &Pane) -> String {
    let l = p.full_label();
    if l.role.is_empty() { l.title } else { l.role }
}

/// [`AskGo`] for the agent `p`.
pub fn ask_go(p: &Pane) -> AskGo {
    match &p.ask {
        _ if !needs(p) => AskGo::NotWaiting,
        Some(_) => AskGo::Popup,
        None => AskGo::Jump,
    }
}

/// The step `esc` takes, first that applies (7.1): a failure note, the
/// overlay, the find field, the kept filter, the board.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EscStep {
    Note,
    Overlay,
    Page,
    Field,
    Filter,
    Board,
}

pub fn esc_step(sticky_note: bool, overlay: bool, page: bool, field: bool, filter: bool) -> EscStep {
    if sticky_note {
        EscStep::Note
    } else if overlay {
        EscStep::Overlay
    } else if page {
        EscStep::Page
    } else if field {
        EscStep::Field
    } else if filter {
        EscStep::Filter
    } else {
        EscStep::Board
    }
}

/// The list's state: the selection and the viewport. Every method
/// takes the panes, so a refresh and a key go through the same rules.
#[derive(Clone, Debug, PartialEq)]
pub struct Nav {
    /// the selected agent's pane id: an identity, never an index (D5)
    pub sel: String,
    /// the first row on screen
    pub top: usize,
    /// the row the selection was last placed on
    row: usize,
    /// no row yet: the first placement scrolls only as far as it must
    placed: bool,
    /// the find filter, typed or kept (D7); empty is no filter
    pub filter: String,
    /// the find field is open and has the keys
    pub field: bool,
    /// the agents under the done line show (`d`, #3281), as the next board has them too
    pub done: bool,
    /// they show on this board, whatever `done` says, as the selection came to one of them ([`Nav::reveal`])
    now: bool,
    /// the agent's screen shows (`w`, #3281), as the next board has it too
    pub live: bool,
    /// how the list stood before it did
    back: Option<Back>,
    /// the page of `i` is open, from this row on
    pub page: Option<usize>,
    /// the list was scrolled and the selection stayed, so it may be out of sight until the next key: the first agent in
    /// sight, by pane id, and the rows above it, which hold the view while agents come and go
    held: Option<(String, usize)>,
    /// the clock of the read, in epoch seconds
    pub clock: u64,
    /// the sessions that the rows name
    sessions: Sessions,
    /// the board's part of the screen, as [`Nav::settle`] got it last
    area: Rect,
    /// the rows the list shows there. With `gaps` and `found` it is the one answer that the draw, the keys and the taps take:
    /// only [`Nav::place`] works it out
    room: usize,
    /// the rows that the list asked for when the board opened ([`Nav::over`])
    wants: Option<Wants>,
    /// the popup's rows at its opening, and those of the window around it. None outside a popup of the board's key
    pub popup: Option<(u16, u16)>,
    /// whether the list has the empty rows between its parts: where all of what it asked for fits
    gaps: bool,
    /// the same for what the filter finds, worked out when the filter or the room changes. None when it is to be worked out
    found: Option<bool>,
    /// how the list stood when the find field opened
    before: Option<Back>,
    /// the box under the agent's screen
    pub msg: message::Message,
    /// the question of the agent whose screen shows, or of the one a person answers (#1507)
    pub ask: Option<Popup>,
}

/// A wheel notch on the list, in rows.
const WHEEL: usize = 3;

/// `n` steps along `ks` (sorted rows) from `r`, wrapping; `None` when empty.
fn cycle(ks: &[usize], r: usize, fwd: bool) -> Option<usize> {
    if fwd {
        ks.iter().find(|&&k| k > r).or(ks.first()).copied()
    } else {
        ks.iter().rev().find(|&&k| k < r).or(ks.last()).copied()
    }
}

impl Nav {
    pub fn new(sel: String) -> Self {
        Self {
            sel,
            top: 0,
            row: 0,
            placed: false,
            filter: String::new(),
            field: false,
            done: false,
            now: false,
            live: false,
            back: None,
            page: None,
            held: None,
            clock: 0,
            sessions: Sessions::default(),
            area: Rect::default(),
            room: 0,
            wants: None,
            popup: None,
            gaps: true,
            found: None,
            before: None,
            msg: message::Message::default(),
            ask: None,
        }
    }

    /// The rows the list shows on a board of `area`, under the top part. The open field and the empty row under it take two.
    pub fn list_room(&self, ps: &[Pane], area: Rect) -> usize {
        (chrome::room(area).rows())
            .saturating_sub(usize::from(self.over(ps, area)))
            .saturating_sub(if self.field { 2 } else { 0 })
    }

    /// The rows of the list: those the filter keeps, with the gaps where they fit.
    pub fn rows(&self, ps: &[Pane]) -> Vec<Row> {
        let mut rows = self::rows(ps, &self.filter, self.open());
        let gaps = if self.filtering() {
            self.found.unwrap_or(rows.len() <= self.room)
        } else {
            self.gaps
        };
        // in so few rows a gap could stand alone, with no agent to see
        let tight = self.room < EDGES_MIN && rows.len() > self.room;
        if !gaps || tight {
            rows.retain(|r| *r != Row::Gap);
        }
        rows
    }

    /// [`Sessions::meet`] for its list.
    pub fn meet(&mut self, ps: &[Pane], sorts: bool) {
        self.sessions.meet(ps, sorts);
    }

    /// Works out the room of the list and whether it has its gaps.
    fn place(&mut self, ps: &[Pane]) {
        if !ps.is_empty() {
            self.wants.get_or_insert_with(|| Wants::of(ps));
        }
        // the find field and the line over the list come and go, and take no gap with them
        let area = screen(self.area);
        let free = chrome::room(area).rows().saturating_sub(usize::from(self.head(ps, area).1));
        self.gaps = usize::from(self.asks(ps)) <= free;
        let room = self.list_room(ps, self.area);
        if room != self.room {
            self.found = None;
        }
        self.room = room;
        if self.filtering() {
            let rows = self::rows(ps, &self.filter, true).len();
            self.found.get_or_insert(rows <= room);
        }
    }

    /// A filter is set, typed or kept.
    pub fn filtering(&self) -> bool {
        !self.filter.trim().is_empty()
    }

    /// `/`: open the field on the filter there is, so a kept one is edited. The page of `i` closes, as it hides the field.
    pub fn open_find(&mut self, ps: &[Pane]) {
        self.page = None;
        if !self.field && !self.filtering() {
            self.before = Some(self.stands());
        }
        self.field = true;
        self.settle_again(ps);
    }

    /// `esc` on a kept filter, or the field's `esc`: no filter, no field. The
    /// selection stays on the agent it was on, and where it did not move the list stands as it did before the filter.
    pub fn clear_find(&mut self, ps: &[Pane]) {
        self.filter.clear();
        self.field = false;
        self.reveal(ps, self.sel.clone());
        if let Some(before) = self.before.take().filter(|b| b.sel == self.sel) {
            self.stand(before, ps);
        }
        self.settle_again(ps);
    }

    /// Scrolls the page of `i`, on a board of `area`, by `rows`, or by a screenful. It stops at its last row.
    fn turn(&mut self, down: bool, rows: Option<usize>, ps: &[Pane], area: Rect, th: &Theme) {
        let (Some(top), Some(p)) = (self.page, self.pane(ps)) else { return };
        let (_, text) = under_who(chrome::room(area).body);
        let h = usize::from(text.height);
        let end = top::details(p, ps, self.clock, text.width.into(), th).len().saturating_sub(h);
        let by = rows.unwrap_or(h.saturating_sub(1).max(1));
        let top = top.min(end);
        self.page = Some(if down { (top + by).min(end) } else { top.saturating_sub(by) });
    }

    /// The agents under the done line show.
    pub fn open(&self) -> bool {
        self.done || self.now
    }

    /// Selects agent `id`, where the person comes back to it. One under the closed done line opens the line on this
    /// board, or another agent would take its keys.
    pub fn reveal(&mut self, ps: &[Pane], id: String) {
        self.held = None;
        self.now |= ps.iter().any(|p| p.id == id && p.part == Part::Done);
        self.sel = id;
    }

    /// One key in the field. Close, Help and Refresh are the caller's.
    pub fn find_act(&mut self, k: FindKey, ps: &[Pane]) {
        match k {
            FindKey::Type(c) if self.filter.len() + c.len_utf8() <= FILTER_MAX => self.filter.push(c),
            FindKey::Back => {
                self.filter.pop();
            }
            FindKey::Clear => self.filter.clear(),
            FindKey::Move(a) => return self.act(a, ps),
            FindKey::Keep => {
                self.field = false;
                if !self.filtering() {
                    return self.clear_find(ps);
                }
            }
            FindKey::Cancel => return self.clear_find(ps),
            _ => return,
        }
        self.held = None;
        self.found = None;
        self.settle_again(ps);
    }

    /// The most rows of a failure note. A list cut to [`live::LIST_LOW`] rows gives it one at most, and never the selection's.
    /// While a person writes in the box it has the key line's row alone.
    fn note_rows(&self, ps: &[Pane]) -> usize {
        if self.msg.writes().is_some() {
            return 1;
        }
        let rows = self.rows(ps);
        // a popup is only as high as a short list, which is no low window
        if self.page.is_some() || self.room > usize::from(live::LIST_LOW) || rows.len() <= self.room {
            return NOTE_ROWS;
        }
        let r = self.find(&rows, ps);
        let shown = self.view(&rows, r, self.room);
        let over = usize::from(shown.edges(rows.len(), self.room).0);
        let used = r.filter(|&r| shown.has(r)).map_or(0, |r| over + r - shown.top + 1);
        (1 + self.room.saturating_sub(used)).min(2)
    }

    /// The rows of the list in sight in `room` rows, with the selection on row `r`, where there is one.
    pub fn view(&self, rows: &[Row], r: Option<usize>, room: usize) -> Shown {
        match r.filter(|_| self.held.is_none()) {
            Some(r) => Shown::with(rows, self.top, r, room),
            None => Shown::from(rows, self.top, room),
        }
    }

    /// The selection's row: by identity; one the filter hid, the first match, as the list narrows
    /// (D7); one that is gone, the row now at its place (D5). `None` when no agent is listed. Pure, so render can
    /// call it.
    pub fn find(&self, rows: &[Row], ps: &[Pane]) -> Option<usize> {
        let on = |r: &Row| matches!(r, Row::Agent(i) if ps[*i].id == self.sel);
        let hid = ps.iter().any(|p| p.id == self.sel);
        let place = if hid { 0 } else { self.row };
        rows.iter().position(on).or_else(|| near(rows, place))
    }

    /// Make the agent nearest row `r` the selection (#313), and give its row.
    fn put(&mut self, rows: &[Row], ps: &[Pane], r: usize) -> Option<usize> {
        let r = near(rows, r)?;
        if let Row::Agent(i) = rows[r] {
            (self.sel, self.row) = (ps[i].id.clone(), r);
        }
        Some(r)
    }

    /// Keep the viewport in the list and the selection, on row `r`, in the viewport.
    fn clamp(&mut self, rows: &[Row], r: Option<usize>, room: usize) {
        self.top = self.view(rows, r, room).top;
    }

    /// Re-place the selection after the rows changed under it: by identity, on the screen row it had where that fits, so the
    /// viewport moves and the cursor does not (D5).
    pub fn settle(&mut self, ps: &[Pane], area: Rect) {
        self.area = area;
        self.settle_again(ps);
    }

    /// [`Nav::settle`] in the same window, after a key.
    fn settle_again(&mut self, ps: &[Pane]) {
        self.place(ps);
        let room = self.room;
        let rows = self.rows(ps);
        let r = self.find(&rows, ps);
        if let Some((id, above)) = self.held.take() {
            let first = rows.iter().position(|r| matches!(r, Row::Agent(i) if ps[*i].id == id));
            let at = Shown::from(&rows, first.map_or(self.top, |k| k.saturating_sub(above)), room.max(1));
            let on = r.filter(|&r| matches!(rows[r], Row::Agent(i) if ps[i].id == self.sel));
            // the choice falls on what is seen, or Enter would open an agent that is not
            if let Some(r) = on.or_else(|| at.nearest(&rows, at.top)) {
                self.put(&rows, ps, r);
            }
            return self.hold(at, &rows, ps);
        }
        if let Some(r) = r {
            if self.placed {
                let screen = self.row.saturating_sub(self.top);
                self.top = r.saturating_sub(screen);
            }
            self.put(&rows, ps, r);
        }
        self.placed = r.is_some();
        self.clamp(&rows, r, room);
    }

    /// `d`: shows or hides the agents under the done line. Shown, the first of them comes in sight, with as many more
    /// as fit under the line. The selection stays, in sight only where it still fits. One that goes with them moves to the
    /// nearest agent above. A filter shows what it finds, so there it does nothing.
    pub fn toggle_done(&mut self, ps: &[Pane]) {
        if self.filtering() {
            return;
        }
        self.done = !self.open();
        self.now = false;
        if let Some(wants) = &mut self.wants {
            wants.open = Wants::of(ps).open;
        }
        self.place(ps);
        let rows = self.rows(ps);
        if !self.done && ps.iter().any(|p| p.id == self.sel && p.part == Part::Done) {
            self.put(&rows, ps, self.row);
        }
        self.held = None;
        self.settle_again(ps);
        let (rows, room) = (self.rows(ps), self.room.max(1));
        let line = rows.iter().position(|r| matches!(r, Row::Rest));
        let Some(line) = line.filter(|_| self.done) else { return };
        if self.view(&rows, self.find(&rows, ps), room).last == rows.len() {
            return;
        }
        let all = Shown::from(&rows, line, room);
        let both = Shown::from(&rows, self.row, room);
        let at = if !all.has(self.row) && both.has(line + 1) { both } else { all };
        self.hold(at, &rows, ps);
    }

    /// Scrolls to `at` and leaves the selection, which may be out of sight.
    fn hold(&mut self, at: Shown, rows: &[Row], ps: &[Pane]) {
        self.top = at.top;
        // in a very low window it can stand just below the view
        let k = near(rows, at.top).filter(|_| !at.has(self.row));
        self.held = k.and_then(|k| match rows[k] {
            Row::Agent(i) => Some((ps[i].id.clone(), k.saturating_sub(at.top))),
            _ => None,
        });
    }

    /// The selected agent; `None` when the filter keeps none, or when all are done and hidden.
    pub fn pane<'p>(&self, ps: &'p [Pane]) -> Option<&'p Pane> {
        let rows = self.rows(ps);
        match rows[self.find(&rows, ps)?] {
            Row::Agent(i) => Some(&ps[i]),
            _ => None,
        }
    }

    /// A tap on row `i` of the list selects it. The done line shows or hides its agents, an empty
    /// line does nothing, and the line that says what is out of sight scrolls there and leaves the selection. True when
    /// it was selected already.
    pub fn tap(&mut self, i: usize, ps: &[Pane]) -> bool {
        let rows = self.rows(ps);
        if i >= ABOVE {
            let room = self.room.max(1);
            let Some(r) = self.find(&rows, ps) else { return false };
            let at = self.view(&rows, Some(r), room).page(&rows, i == BELOW, room);
            self.row = r;
            self.hold(at, &rows, ps);
            return false;
        }
        match rows.get(i) {
            Some(Row::Rest) => {
                self.toggle_done(ps);
                return false;
            }
            Some(Row::Gap) => return false,
            _ => {}
        }
        let Some(was) = self.find(&rows, ps) else { return false };
        let r = i;
        // the view stays where it was tapped
        let top = self.view(&rows, Some(was), self.room.max(1)).top;
        let on = self.put(&rows, ps, r);
        self.top = top;
        self.held = None;
        self.clamp(&rows, on, self.room.max(1));
        r == was
    }

    /// A wheel notch scrolls the list, and the selection stays on screen.
    pub fn wheel(&mut self, down: bool, ps: &[Pane]) {
        let (rows, room) = (self.rows(ps), self.room.max(1));
        let Some(r) = self.find(&rows, ps) else { return };
        let at = self.view(&rows, Some(r), room);
        // no agent is scrolled past unseen
        let n = WHEEL.min(at.last - at.top).max(1);
        let on = |top: usize| if down { top + n } else { top.saturating_sub(n) };
        let mut to = Shown::from(&rows, on(at.top), room);
        // two rows can hold the done line and no agent
        if !rows[to.top..to.last].iter().any(|r| matches!(r, Row::Agent(_))) {
            to = Shown::from(&rows, on(to.top), room);
        }
        self.show(to, &rows, ps, r, room);
    }

    /// Scrolls to `at`. The selection, on row `r`, only moves to stay in sight.
    fn show(&mut self, at: Shown, rows: &[Row], ps: &[Pane], r: usize, room: usize) {
        self.top = at.top;
        self.held = None;
        let on = at.nearest(rows, r).and_then(|k| self.put(rows, ps, k));
        self.clamp(rows, on, room);
    }

    /// One key on the list as it is drawn (D4, D6).
    pub fn act(&mut self, a: Act, ps: &[Pane]) {
        let rows = self.rows(ps);
        // with no agent listed there is none to move to
        let Some(r) = self.find(&rows, ps) else { return };
        let room = self.room.max(1);
        // the viewport render draws, which a resize may have moved
        self.row = r;
        if matches!(a, Act::PageUp | Act::PageDown) {
            let at = self.view(&rows, Some(r), room).page(&rows, a == Act::PageDown, room);
            return self.show(at, &rows, ps, r, room);
        }
        self.held = None;
        self.clamp(&rows, Some(r), room);
        let agents: Vec<usize> = (0..rows.len()).filter(|&k| matches!(rows[k], Row::Agent(_))).collect();
        // `n` and `p` stop at the first agent of each run of one session
        let of = |k: usize| if let Row::Agent(i) = rows[k] { session(&ps[i]) } else { "" };
        let firsts = || -> Vec<usize> {
            let new = |(k, &a): (usize, &usize)| (k == 0 || of(agents[k - 1]) != of(a)).then_some(a);
            agents.iter().enumerate().filter_map(new).collect()
        };
        let to = match a {
            Act::Up => agents.iter().rev().find(|&&k| k < r).copied(),
            Act::Down => agents.iter().find(|&&k| k > r).copied(),
            Act::First => agents.first().copied(),
            Act::Last => agents.last().copied(),
            Act::Next => cycle(&agents, r, true),
            Act::Prev => cycle(&agents, r, false),
            Act::NextSess => cycle(&firsts(), r, true),
            Act::PrevSess => cycle(&firsts(), r, false),
            Act::NextNeeds => {
                let needs: Vec<usize> = agents
                    .iter()
                    .copied()
                    .filter(|&k| matches!(rows[k], Row::Agent(i) if needs(&ps[i])))
                    .collect();
                cycle(&needs, r, true)
            }
            // the row that stands there now, counted from the first one in sight
            Act::Tile(n) => agents
                .iter()
                .copied()
                .filter(|&k| k >= self.top)
                .nth(usize::from(n).saturating_sub(1)),
            _ => None,
        };
        let Some(t) = to else { return };
        let on = self.put(&rows, ps, t);
        self.clamp(&rows, on, room);
        // the done line has no key of its own, so it shows with the last agent over it and the first one under it
        let to = if agents.last() == Some(&self.row) {
            Shown::from(&rows, rows.len(), room)
        } else if self.row == self.top && self.top > 0 && rows[self.top - 1] == Row::Rest {
            Shown::from(&rows, self.top - 1, room)
        } else {
            return;
        };
        if to.has(self.row) {
            self.top = to.top;
        }
    }
}

/// The digit that picks agent `p`, or none.
fn digit(p: &Pane) -> String {
    if p.num == 0 { String::new() } else { p.num.to_string() }
}

/// How long the agent has been so, at the end of its row.
fn age(secs: u64, th: &Theme) -> Span<'static> {
    Span::styled(fmt_age(secs), Style::new().fg(th.meta))
}
/// The least a row's branch keeps.
const BRANCH_MIN: usize = 6;

/// Where the pane works (#3064): its project, the repo that all its worktrees share, else its
/// folder's name; and its folder's name, `""` when that is the project's. Both come from the disk,
/// so both are cleaned ([`crate::panel::project::name`]).
fn place_of(p: &Pane) -> (String, String) {
    let dir = if p.dir.is_empty() { &p.path } else { &p.dir };
    let folder = crate::panel::project::name(dir);
    match facts::repo(&p.loc) {
        "" => (folder, String::new()),
        repo if repo == folder => (folder, String::new()),
        repo => (repo.to_string(), folder),
    }
}

/// The account that pays for the agent, as every screen names it ([`accounts::shown`](crate::data::accounts::shown)).
fn account(p: &Pane) -> Option<String> {
    p.account.as_deref().map(crate::data::accounts::shown)
}

/// The cells of the longest account of `ps`, 0 with none to tell.
fn account_w(ps: &[Pane]) -> usize {
    // a new agent is `account ?` until its first hook, and no row moves when its account is known
    let unseen = crate::data::accounts::shown(crate::data::accounts::UNSEEN).width();
    ps.iter().filter_map(account).map(|a| a.width().max(unseen)).max().unwrap_or(0)
}

/// What tells agent `p` from the others of `ps` with its name `name`, `""` for nothing. That is its session where another has the same
/// name, unless a `column` has it. With two of one name in one session it is the first words of its project that no other of
/// them starts with, such as `tmux` for tmux-tools beside blueprint.
fn told_by(p: &Pane, name: &str, ps: &[Pane], g: &Glyphs, column: bool) -> String {
    let twins: Vec<&Pane> = ps.iter().filter(|o| o.id != p.id && o.full_label().name(g) == name).collect();
    let near: Vec<String> = twins.iter().filter(|o| session(o) == session(p)).map(|o| place_of(o).0).collect();
    let whole = place_of(p).0;
    // a project that they all share tells nothing
    if near.iter().any(|t| *t != whole) {
        let ends = whole.match_indices(['-', '_', '.', ' ']).map(|(i, _)| i).filter(|i| *i > 0);
        let short = ends.map(|i| &whole[..i]).find(|s| !near.iter().any(|t| t.starts_with(s)));
        short.unwrap_or(&whole).to_string()
    } else if !column && twins.iter().any(|o| session(o) != session(p)) {
        session(p).to_string()
    } else {
        String::new()
    }
}

/// The agent as a message and a row in `w` columns name it: its name, and behind it what tells it from the others of `ps`
/// ([`told_by`]), which never goes. The name gives way to it first, and then both are cut so that no two rows look the same.
fn row_label(p: &Pane, ps: &[Pane], g: &Glyphs, column: bool, w: usize) -> String {
    let name = p.full_label().name(g);
    let behind = told_by(p, &name, ps, g, column);
    if behind.is_empty() {
        return g.trunc(&name, w);
    }
    let sep = format!(" {} ", g.dot);
    let whole = format!("{name}{sep}{behind}");
    if whole.width() <= w {
        return whole;
    }
    let (mut names, mut behinds) = (BTreeSet::new(), BTreeSet::new());
    for o in ps.iter().filter(|o| !column || session(o) == session(p)) {
        let its = o.full_label().name(g);
        let told = told_by(o, &its, ps, g, column);
        if !told.is_empty() {
            if its == name {
                behinds.insert(told);
            }
            names.insert(its);
        }
    }
    let room = w.saturating_sub(sep.width());
    let longest = behinds.iter().map(|b| b.width()).max().unwrap_or(0);
    let most = longest.min(room.saturating_sub(name.width().min(NAME_LEAST)));
    let cut = |of: &BTreeSet<String>, text: &str, w: usize| {
        let of: Vec<&str> = of.iter().map(String::as_str).collect();
        cut_apart(&of, w, g).remove(text).unwrap_or_default()
    };
    let behind = cut(&behinds, &behind, most);
    format!("{}{sep}{behind}", cut(&names, &name, room.saturating_sub(most)))
}

/// The least of its name that a row keeps before its project.
const NAME_LEAST: usize = 4;

/// `name` and `behind` in `w` columns. Of a label that is too long `behind` is cut first, and goes whole before the name is.
fn beside(name: &str, behind: &str, g: &Glyphs, w: usize) -> String {
    if behind.is_empty() {
        return g.trunc(name, w);
    }
    let head = format!("{name} {} ", g.dot);
    let left = w.saturating_sub(head.width());
    if left < behind.width().min(SESSION_MIN) {
        return g.trunc(name, w);
    }
    format!("{head}{}", g.trunc(behind, left))
}

fn tile_label(p: &Pane, g: &Glyphs, w: usize) -> String {
    beside(&p.full_label().name(g), session(p), g, w)
}

/// The least a cut session keeps.
const SESSION_MIN: usize = 6;

/// An agent's label, its name before the first separator and the rest dim. The name is the lit row's or tile's as in
/// every list ([`chrome::name`]), else in `style`.
fn label_spans(label: String, sel: bool, style: Style, th: &Theme) -> [Span<'static>; 2] {
    let at = label.find(&format!(" {} ", th.g.dot)).unwrap_or(label.len());
    let (name, rest) = label.split_at(at);
    let style = if sel { chrome::name(th, true) } else { style };
    [
        Span::styled(name.to_string(), style),
        Span::styled(rest.to_string(), Style::new().fg(th.meta)),
    ]
}

/// #3062: the pane's open panel, and its call: running, answered, back with a question, or failed.
fn panel_mark(p: &Pane, th: &Theme) -> Option<Span<'static>> {
    let g = &th.g;
    let (call, c) = match p.panel.as_str() {
        "open" => ("", th.meta),
        "running" => (g.running, th.running),
        "done" => (g.done, th.done),
        "asks" => ("?", th.needs),
        "error" => (g.error, th.needs),
        _ => return None,
    };
    Some(Span::styled(format!("{}{call}", g.panel), Style::new().fg(c)))
}

/// The texts of `names`, each there once, in `w` cells. A name is cut at its end. Those that would look the same then keep
/// what tells them apart too: the end, as in `shop-fr…web` and `shop-fr…app`, or the start of each word that differs, as in
/// `cus…bac-api`. Where neither does, the name's number in the list stands there.
fn cut_apart<'a>(names: &[&'a str], w: usize, g: &Glyphs) -> HashMap<&'a str, String> {
    const ENDS: [char; 3] = ['-', '_', ' '];
    let plain: Vec<String> = names.iter().map(|n| g.trunc(n, w)).collect();
    let twins = |i: usize| (0..names.len()).filter(|&o| o != i && plain[o] == plain[i]).collect::<Vec<_>>();
    let room = w.saturating_sub(g.ellipsis.width() + CUT_HEAD.min(w.saturating_sub(1) / 2));
    // the end of name `i`, from the word on in which it is no longer the same as its twins
    let end = |i: usize, last: bool| {
        let name = names[i];
        let same = twins(i).into_iter().map(|o| {
            let differ = name.char_indices().zip(names[o].chars()).find(|((_, a), b)| a != b);
            differ.map_or(name.len().min(names[o].len()), |((at, _), _)| at)
        });
        let at = if last { same.max() } else { same.min() }.unwrap_or(0);
        let word = name[..at].rfind(ENDS).map_or(0, |i| i + 1);
        g.trunc(&name[if name[word..at].width() < room { word } else { at }..], room)
    };
    // as much of each word in which it differs as all of them have room for
    let words = |i: usize| {
        let of = |i: usize| names[i].split(ENDS).collect::<Vec<_>>();
        let others: Vec<Vec<&str>> = twins(i).into_iter().map(of).collect();
        let differ = of(i)
            .into_iter()
            .enumerate()
            .filter(|(k, word)| others.iter().any(|o| o.get(*k) != Some(word)));
        let differ: Vec<&str> = differ.map(|(_, word)| word).collect();
        let cut = |k: usize| differ.iter().map(|word| head(word, k)).collect::<Vec<_>>().join("-");
        (1..=room).rev().map(cut).find(|c| c.width() <= room).unwrap_or_default()
    };
    let with = |end: &dyn Fn(usize) -> String| -> Vec<String> {
        let cut = |i: usize| {
            let end = end(i);
            format!("{}{end}", g.trunc(names[i], w.saturating_sub(end.width())))
        };
        let all = 0..names.len();
        all.map(|i| if twins(i).is_empty() { plain[i].clone() } else { cut(i) }).collect()
    };
    let ways: [&dyn Fn(usize) -> String; 3] = [&|i| end(i, true), &|i| end(i, false), &words];
    let apart = |cut: &Vec<String>| cut.iter().collect::<HashSet<_>>().len() == cut.len();
    let cut = ways.into_iter().map(with).find(apart);
    let cut = cut.unwrap_or_else(|| with(&|i| (i + 1).to_string()));
    names.iter().copied().zip(cut).collect()
}

/// The least of its start that a name keeps before its end, where there is room.
const CUT_HEAD: usize = 3;

/// The sign and a space, before the name.
const SIGN_W: usize = 2;
/// The name's column, a space behind it counted, in a list of at least the width before it: with a column for the session,
/// and with none.
const NAME_W: [(usize, usize, usize); 4] = [(FULL_FROM, 26, 34), (WIDE_FROM, 20, 26), (TEXT_FROM, 17, 20), (0, 15, 16)];
/// The same column in [`Look::brief`].
const BRIEF_NAME_W: usize = 13;
/// From this width, that of the list in a window of 120 columns, a session has more room, and a row its pull request.
const FULL_FROM: usize = 106;
/// The most of a session's name that a row has, from [`FULL_FROM`] on and under it.
const SESSION_W: (usize, usize) = (24, 11);
/// The least a row keeps for its text beside a long account.
const TEXT_MIN: usize = 12;
/// Under this width a row with a session has no text, as it would have a few letters of each.
const TEXT_FROM: usize = 51;
/// What such a row keeps for its red word and its time.
const WORD_AND_TIME_W: usize = 11;
/// A new task has 45 columns at most (`cockpit-tui name`), one from before that limit 60, so neither is cut there.
const TASK_W: usize = 62;
/// The cells of an action's sign, and those of the time behind it.
const ACT_W: usize = 2;
const TIME_W: usize = 5;
/// From this width a row has the account, and from this one the last commit too.
const WIDE_FROM: usize = 72;
const COMMIT_W: u16 = 140;

/// Whether a list `w` wide has a column for each agent's newest commit. In a narrower one the part over the list names the
/// commit of the agent you are on.
fn commits_in_rows(w: u16) -> bool {
    w >= COMMIT_W
}

/// What each row of the list is drawn with.
struct Look<'a> {
    ps: &'a [Pane],
    /// the row's columns before the sign and those behind it
    lead: usize,
    w: usize,
    /// the columns of the name, of the session and of the account, each with the space behind it, 0 for one that no row has
    name_w: usize,
    session_w: usize,
    account_w: usize,
    /// each session's text in its column
    sessions: HashMap<&'a str, String>,
    /// the names that would look the same in the column, and what each row has in their place
    names: HashMap<String, String>,
    /// the rows have no word, no act and no messages
    brief: bool,
    /// the epoch seconds of the read
    now: u64,
    th: &'a Theme,
}

impl<'a> Look<'a> {
    /// `known`: the sessions, and `account_w`: the cells of the longest account of the list, 0 with none to tell.
    fn new(ps: &'a [Pane], (lead, w): (usize, usize), known: &'a Sessions, account_w: usize, now: u64, th: &'a Theme) -> Self {
        // the name's column goes by the window alone, so that nothing moves when an agent comes or goes
        let name_w = NAME_W.iter().find(|(from, ..)| w >= *from);
        let name_w = name_w.map_or(0, |n| if known.w > 0 { n.1 } else { n.2 });
        let session_w = match known.w {
            0 => 0,
            s if w < TEXT_FROM => (s + 1).min(w.saturating_sub(SIGN_W + name_w + WORD_AND_TIME_W)),
            s => s.min(if w >= FULL_FROM { SESSION_W.0 } else { SESSION_W.1 }) + 2,
        };
        // in a narrower list the part over it alone has the account
        let account_w = if w >= WIDE_FROM && account_w > 0 { account_w + 2 } else { 0 };
        // the text gives way to the account, as long as it has room to do so
        let account_w = account_w.min(w.saturating_sub(SIGN_W + name_w + session_w + ACT_W + TIME_W + TEXT_MIN));
        let names: Vec<&str> = known.names.iter().filter(|_| session_w > 0).map(String::as_str).collect();
        let sessions = cut_apart(&names, session_w.saturating_sub(if w < TEXT_FROM { 1 } else { 2 }), &th.g);
        Self {
            ps,
            lead,
            w,
            name_w,
            session_w,
            account_w,
            sessions,
            names: HashMap::new(),
            brief: false,
            now,
            th,
        }
    }

    /// The short rows of a list with what the lit agent says under it (#3313): the sign, the name, what the agent works on and
    /// the time. The sign's colour says what the red word would. No two names of `rows` look the same.
    fn brief(self, rows: &[Pane]) -> Self {
        let g = &self.th.g;
        let here = rows.iter().any(|p| p.here).then(|| 1 + here_mark(self.th).width());
        let w = BRIEF_NAME_W - 1 - here.unwrap_or(0);
        let whole: BTreeSet<String> = rows.iter().map(|p| p.full_label().name(g)).collect();
        let whole: Vec<&str> = whole.iter().map(String::as_str).collect();
        let cut = cut_apart(&whole, w, g).into_iter().filter(|(name, cut)| *cut != g.trunc(name, w));
        let names = cut.map(|(name, cut)| (name.to_string(), cut)).collect();
        Self {
            names,
            name_w: BRIEF_NAME_W,
            session_w: 0,
            sessions: HashMap::new(),
            brief: true,
            ..self
        }
    }

    /// Whether the rows have no room for what the agent works on.
    fn bare(&self) -> bool {
        self.session_w > 0 && self.w < TEXT_FROM
    }
}

/// The agent's line: `● Builder14   main   Draws the new board   The board shows a long question   >_   4m`. Every column stands
/// at the same place in each row, whatever is in it. One whose agent is `gone` says that.
fn agent_row(p: &Pane, sel: bool, gone: bool, look: &Look) -> Line<'static> {
    let (th, g, w) = (look.th, &look.th.g, look.w);
    let (sign, sign_c) = row_sign(th, p, look.now);
    let (name_w, session_w, account_w) = (look.name_w, look.session_w, look.account_w);
    let commits = commits_in_rows(w.try_into().unwrap_or(u16::MAX));
    let col = |text: &str, w: usize, color| Span::styled(pad(g.trunc(text, w.saturating_sub(2)), w), Style::new().fg(color));
    // #301: an ended agent is dim besides its colour (D17)
    let dim = if p.ended { Modifier::DIM } else { Modifier::empty() };
    let rests = p.ended || p.state >= State::Behind;
    let mut spans = vec![chrome::lit(th, sel)];
    spans.push(Span::raw(" ".repeat(look.lead.saturating_sub(1))));
    spans.push(Span::styled(pad(sign.into(), SIGN_W), sign_c.add_modifier(dim)));
    let here = if p.here { vec![Span::raw(" "), here_mark(th)] } else { vec![] };
    let here_w: usize = here.iter().map(Span::width).sum();
    let label = row_label(p, look.ps, g, session_w > 0, name_w.saturating_sub(1 + here_w));
    // one with its project or session behind it is told by that
    let whole = p.full_label().name(g);
    let cut = look
        .names
        .get(&whole)
        .filter(|_| told_by(p, &whole, look.ps, g, session_w > 0).is_empty());
    let label = cut.cloned().unwrap_or(label);
    let rest = name_w.saturating_sub(label.width() + here_w);
    let name_c = if p.ended { th.quote } else { th.value };
    spans.extend(label_spans(label.clone(), sel, Style::new().fg(name_c).add_modifier(dim), th));
    spans.extend(here);
    spans.push(Span::raw(" ".repeat(rest)));
    let session = look.sessions.get(session(p)).cloned().unwrap_or_default();
    spans.push(Span::styled(pad(session, session_w), Style::new().fg(th.meta)));
    spans.push(col(&account(p).unwrap_or_default(), account_w, th.meta));
    let text_c = if rests { th.meta } else { th.value };
    let time = time_of(p, look.now);
    let sign = g.act(act(p));
    // a word that only some rows have takes its cells off the end of this one's text, so no column keeps room for it
    let (word, word_c) = match p.quiet_at.filter(|_| p.works()) {
        // before `Failed`, as a turn that failed on its account's limit is both, and its sign says that it failed
        _ if spent_shown(p) => (SPENT_WORD.to_string(), th.needs),
        _ if urgent(p) => (urgent_word(p).to_string(), th.needs),
        Some(_) if look.bare() => ("quiet".into(), th.behind),
        Some(t) => (format!("quiet {}", fmt_age(look.now.saturating_sub(t))), th.behind),
        None => (String::new(), th.meta),
    };
    // a word has the room of the rest there
    let alone = look.bare() && !word.is_empty();
    let sign = if alone { "" } else { sign };
    // a red word stands in the cells of the sign that its row doesn't have
    let gap = if word.is_empty() || sign.is_empty() { "" } else { "  " };
    let sign = if word.is_empty() || !sign.is_empty() {
        format!("{sign:>ACT_W$}")
    } else {
        String::new()
    };
    let mail = mail(p)
        .filter(|_| !alone)
        .map_or(String::new(), |(n, _)| format!("{}{n}  ", g.mail));
    let ends = [
        Span::styled(mail, Style::new().fg(th.behind)),
        Span::styled(word, Style::new().fg(word_c)),
        Span::styled(format!("{gap}{sign}"), Style::new().fg(th.meta)),
    ];
    let ends = if look.brief { Default::default() } else { ends };
    let time_w = TIME_W.max(time.width() + 1);
    let ends_w = ends.iter().map(Span::width).sum::<usize>() + time_w;
    let left = w.saturating_sub(SIGN_W + name_w + session_w + account_w + ends_w);
    // its description in every state, else its title, else its folder. An agent with no name has that in the name's place,
    // and where it stands there whole it is said once
    let about = Some(p.label()).filter(|a| label != *a && !label.starts_with(&format!("{a} {} ", g.dot)));
    let about = if gone { Some("gone") } else { about.filter(|_| !look.bare()) }.unwrap_or_default();
    // a number that agents share tells none of them apart
    let pull = top::open_pull(p).filter(|_| w >= FULL_FROM && !top::shares(p, look.ps));
    let pull = pull
        .map(|n| n.name() + " ")
        .filter(|n| n.width() + TEXT_MIN <= left)
        .unwrap_or_default();
    let left = left - pull.width();
    let task_w = TASK_W - pull.width();
    spans.push(Span::styled(pull, Style::new().fg(th.meta)));
    match top::commit(p, look.ps, look.now).filter(|_| commits) {
        Some((_, subject)) => {
            spans.push(col(about, task_w, text_c));
            spans.push(col(&subject, left.saturating_sub(task_w), th.meta));
        }
        // the time has its own space before it
        None if look.brief => spans.push(Span::styled(pad(g.trunc(about, left), left), Style::new().fg(text_c))),
        None => spans.push(col(about, left, text_c)),
    }
    spans.extend(ends);
    let old = p.began().is_some_and(|(t, _)| look.now.saturating_sub(t) >= SINCE[0]);
    let time_c = match () {
        _ if urgent(p) => th.needs,
        _ if old && !p.ended => th.behind,
        _ => th.meta,
    };
    spans.push(Span::styled(format!("{time:>time_w$}"), Style::new().fg(time_c)));
    Line::from(spans)
}

/// How many messages of other agents wait for an agent, and what brings it to them. None in a running turn, which a
/// wake reaches. A sentence that says to type would not do: an agent that was told and did not
/// read hears nothing new then, nor does one whose person did not let a held wake in.
fn mail(p: &Pane) -> Option<(usize, &'static str)> {
    let by = match () {
        _ if p.ended => "resume that conversation",
        _ if !p.wakes => "run /reload-plugins there",
        _ if p.unread == 1 => "tell it to read it",
        _ => "tell it to read them",
    };
    let shown = !p.other && (p.ended || p.state != State::Running);
    (shown && p.unread > 0).then_some((p.unread, by))
}

/// The word for an agent that waits for you or failed, as the frame over the list and its row have it. It is `Allow?` only
/// where the hooks named the call that waits for a yes, a plan's too, and no question is open.
fn urgent_word(p: &Pane) -> &'static str {
    match p.state {
        State::Error => "Failed",
        _ if p.permit && p.question.is_none() => "Allow?",
        _ => "Asks",
    }
}

/// The line that counts the agents that rest (#3281), after `lead` cells and in `w`.
fn rest_row(agents: &[&Pane], show: Option<bool>, lead: usize, w: usize, th: &Theme) -> Line<'static> {
    // the word is what `d` and a tap on the line do; it ends where the times do and is never cut
    let word = show.map_or("", |shown| if shown { "Hide" } else { "Show" });
    let mut spans = vec![Span::raw(" ".repeat(lead))];
    spans.extend(rest_words(agents, w.saturating_sub(word.len() + 1), th));
    let used = spans.iter().map(Span::width).sum::<usize>() - lead;
    spans.push(Span::raw(" ".repeat(w.saturating_sub(word.len() + used))));
    spans.push(Span::styled(word, Style::new().fg(th.accent)));
    Line::from(spans)
}

/// What those that rest are, in `w` cells: `✓ 5 done, 1 to review, 1 idle`. What does not fit goes whole, the last first.
fn rest_words(agents: &[&Pane], w: usize, th: &Theme) -> Vec<Span<'static>> {
    let count = |f: &dyn Fn(&Pane) -> bool| agents.iter().filter(|p| f(p)).count();
    let done = |p: &Pane| p.state == State::Done && !p.ended;
    let all = [
        (count(&done), "done"),
        (count(&|p| done(p) && p.review == "pending"), "to review"),
        (count(&|p| mail(p).is_some()), "with messages"),
        (count(&|p| !done(p) && !p.ended), "idle"),
        (count(&|p| p.ended), ENDED),
    ];
    let mut says: Vec<String> = all.iter().filter(|(n, _)| *n > 0).map(|(n, word)| format!("{n} {word}")).collect();
    let mark = format!("{} ", th.g.done);
    while says.len() > 1 && mark.width() + says.join(", ").width() > w {
        says.pop();
    }
    vec![Span::styled(format!("{mark}{}", says.join(", ")), Style::new().fg(th.meta))]
}

/// The line at an edge of the list, for the rows `gone` that lie beyond it: `↓ 1 waits for you · 2 more · ✓ 4 done`. Who
/// waits comes first, then who failed, who is [`stuck`] and whose answer you have not seen. In `w` cells the first three are
/// never cut: the done ones go first, then the count of the others, then words of the four, then the answers. The done ones are named when their line is beyond too: those of
/// `gone`, or `rest`, all of them, while they are hidden.
fn beyond(arrow: &str, gone: &[Row], ps: &[Pane], rest: &[&Pane], w: usize, now: u64, th: &Theme) -> Line<'static> {
    let line = gone.iter().any(|r| matches!(r, Row::Rest));
    let agents = gone.iter().filter_map(|r| if let Row::Agent(i) = r { Some(&ps[*i]) } else { None });
    let (its, others): (Vec<&Pane>, Vec<&Pane>) = agents.partition(|p| line && p.part == Part::Done);
    let rest = if rest.is_empty() { its.as_slice() } else { rest };
    let many = |f: &dyn Fn(&Pane) -> bool| others.iter().filter(|p| f(p)).count();
    let (wait, failed, still) = (many(&needs), many(&|p| urgent(p) && !needs(p)), many(&|p| stuck(p, now)));
    let unseen = many(&|p| p.calls_back(now));
    let more = others.len() - wait - failed - still - unseen;
    let dim = Style::new().fg(th.meta);
    let hours = fmt_age(SINCE[1]);
    let calls = |waits: &str, quiet: &str, not_seen: &str| -> Vec<Span<'static>> {
        let all = [
            (wait, format!("{wait} {waits}"), th.needs),
            (failed, format!("{failed} failed"), th.needs),
            (still, format!("{still} {quiet} {hours}"), th.behind),
            (unseen, format!("{unseen} {not_seen}"), th.running),
        ];
        let shown = all.into_iter().filter(|(n, ..)| *n > 0);
        shown.map(|(_, text, color)| Span::styled(text, Style::new().fg(color))).collect()
    };
    let sep = Span::styled(format!(" {} ", th.g.dot), dim);
    let head = Span::styled(format!(" {arrow} "), dim);
    let used = |parts: &[Span]| head.width() + parts.iter().map(|p| p.width() + sep.width()).sum::<usize>();
    let whole = calls(waits(wait), "quiet for", "not seen");
    let mut parts = if used(&whole) <= w + sep.width() {
        whole
    } else {
        calls(waits(wait).split(' ').next().unwrap_or_default(), "quiet", th.g.done)
    };
    if unseen > 0 && parts.len() > 1 && used(&parts) > w + sep.width() {
        parts.pop();
    }
    let more = (more > 0).then(|| vec![Span::styled(format!("{more} more"), dim)]);
    let done = (line && !rest.is_empty()).then(|| {
        rest_words(
            rest,
            w.saturating_sub(used(&parts) + more.as_ref().map_or(0, |m| m[0].width() + sep.width())),
            th,
        )
    });
    for part in [more, done].into_iter().flatten().flatten() {
        if parts.is_empty() || used(&parts) + part.width() <= w {
            parts.push(part);
        }
    }
    let mut spans = vec![head.clone()];
    for (i, part) in parts.into_iter().enumerate() {
        if i > 0 {
            spans.push(sep.clone());
        }
        spans.push(part);
    }
    Line::from(spans)
}

/// What `n` agents do that wait for you.
fn waits(n: usize) -> &'static str {
    if n == 1 { "waits for you" } else { "wait for you" }
}

fn list_board(f: &mut Frame, area: Rect, v: &View, nav: &Nav) -> Drawn {
    let th = v.th;
    let room = nav.room.max(1);
    let rows = nav.rows(v.panes);
    let r = nav.find(&rows, v.panes);
    let on = match r.map(|r| &rows[r]) {
        Some(Row::Agent(i)) => Some(*i),
        _ => None,
    };
    if let (Some(top), Some(i)) = (nav.page, on) {
        return page_board(f, area, v, nav, top, &v.panes[i]);
    }
    // the same clamp Nav applies; a resize can land between a key and a draw
    let shown = nav.view(&rows, r, room);
    let Shown { top, last } = shown;
    let kept: Vec<usize> = (0..v.panes.len()).filter(|&i| find_match(&v.panes[i], &nav.filter)).collect();
    // only a filter says how many it finds; what is out of sight is counted at the list's edges
    let count = if nav.filtering() {
        format!("{} of {}", kept.len(), v.panes.len())
    } else {
        String::new()
    };
    let hints = if nav.field {
        // the field has the keys, so its keys are the bar (D19)
        find_hints(&th.g, !rows.is_empty())
    } else if nav.msg.writes().is_some() {
        chrome::pairs(&[("Enter", "send"), ("esc", "to the board")])
    } else if let Some(a) = nav.ask.as_ref().filter(|a| a.on) {
        a.hints(th, true)
    } else if rows.is_empty() && nav.filtering() {
        chrome::pairs(&[("/", "edit"), ("?", "keys"), ("esc", "clear filter")])
    } else {
        keys_on(v, nav.pane(v.panes))
    };
    let (plan, _) = nav.head(v.panes, area);
    let head = nav.over(v.panes, area);
    let whole = area;
    let (area, side) = live::split(area, nav.live);
    let mut drawn = frame(f, area, v, hints, count);
    live::draw(f, whole, v, nav, &mut drawn);
    if nav.covers(v.panes, whole) {
        return drawn;
    }
    let mut body = chrome::with_margin(area, chrome::room(area).body);
    let text = chrome::room(area).body;
    if head <= body.height {
        let line = Rect {
            x: area.x,
            width: area.width,
            y: body.y + head - 1,
            height: 1,
        };
        let rule = th.g.plain.horizontal_top.repeat(usize::from(line.width));
        f.render_widget(Line::styled(rule, Style::new().fg(th.faint)), line);
        let over = Rect { height: head - 1, ..text };
        if let Some(i) = on.filter(|_| side.is_some() || !nav.live) {
            let beside = nav.answers_beside(v.panes, whole, th);
            top::draw(f, over, &v.panes[i], v.panes, plan, beside, nav.clock, th);
        }
    }
    let head = head.min(body.height);
    body.y += head;
    body.height -= head;
    let lead = usize::from(text.x - body.x);
    let mut inner = body;
    if nav.field && inner.height >= 2 {
        let [field, _, rest] = Layout::vertical([Constraint::Length(1), Constraint::Length(1), Constraint::Min(0)]).areas(inner);
        f.render_widget(find_field(th, &nav.filter, field.width as usize), field);
        inner = rest;
    }

    if rows.is_empty() && nav.filtering() {
        f.render_widget(Paragraph::new(no_match(th, nav, inner.width as usize)), inner);
    } else {
        let w = inner.width as usize;
        let look = Look::new(v.panes, (lead, w - lead), &nav.sessions, account_w(v.panes), nav.clock, th);
        let lines: Vec<Line> = rows[top..last]
            .iter()
            .enumerate()
            .map(|(k, row)| {
                let sel = Some(top + k) == r;
                match row {
                    Row::Rest => {
                        let agents: Vec<&Pane> = kept.iter().map(|&i| &v.panes[i]).filter(|p| p.part == Part::Done).collect();
                        rest_row(&agents, (!nav.filtering()).then_some(nav.open()), lead, w - lead, th)
                    }
                    Row::Agent(i) => agent_row(&v.panes[*i], sel, false, &look),
                    Row::Gap => Line::default(),
                }
            })
            .collect();
        let (more_up, more_down) = shown.edges(rows.len(), room);
        let edge = |on| Constraint::Length(u16::from(on));
        let [above, list, below] = Layout::vertical([edge(more_up), Constraint::Min(0), edge(more_down)]).areas(inner);
        f.render_widget(Paragraph::new(lines), list);
        // those that show have rows of their own to count
        let hidden = !(nav.open() || nav.filtering());
        let rest: Vec<&Pane> = kept
            .iter()
            .map(|&i| &v.panes[i])
            .filter(|p| hidden && p.part == Part::Done)
            .collect();
        let lines = shown.lines(&rows, room, th, |arrow, gone| beyond(arrow, gone, v.panes, &rest, w, nav.clock, th));
        if shown.one(rows.len(), room) && !v.lost {
            // `beyond` starts with a space, the arrow up and a space: they scroll up, the rest of the line scrolls down
            let up = Rect {
                width: below.width.min(3),
                ..below
            };
            drawn.add(up, Hit::Row(ABOVE));
        }
        for (line, at, hit) in lines
            .into_iter()
            .zip([above, below])
            .zip([ABOVE, BELOW])
            .map(|((l, at), hit)| (l, at, hit))
        {
            let Some(line) = line else { continue };
            f.render_widget(line, at);
            if !v.lost {
                drawn.add(at, Hit::Row(hit));
            }
        }
        // after a scroll other rows stand there, which the second half of a double tap is not for
        drawn.list = Some(rows_at(list, top));
        // with tmux lost its words stand over the last rows, and no agent can be reached
        for (at, k) in list.rows().zip(top..last).filter(|_| !v.lost) {
            drawn.add(at, Hit::Row(k));
        }
    }
    drawn
}

// ------------------------------------------------ the page of one agent (#3281)

/// The rows over the text of the page: the agent and an empty one.
const WHO: u16 = 2;

/// `area` as the agent's row and the room under it.
fn under_who(area: Rect) -> (Rect, Rect) {
    let [who, _, rest] = Layout::vertical([Constraint::Length(1), Constraint::Length(WHO - 1), Constraint::Min(0)]).areas(area);
    (who, rest)
}

/// The page of `i` in place of the list: all that the board knows of agent `p`, from row `top` on.
fn page_board(f: &mut Frame, area: Rect, v: &View, nav: &Nav, top: usize, p: &Pane) -> Drawn {
    let th = v.th;
    let (who, text) = under_who(chrome::room(area).body);
    let (h, w) = (usize::from(text.height), usize::from(text.width));
    let rows = top::details(p, v.panes, nav.clock, w, th);
    let top = top.min(rows.len().saturating_sub(h));
    let mut hints = chrome::pairs(&[("Enter", "open"), ("r", "changes"), ("esc", "back")]);
    let mut count = String::new();
    if rows.len() > h {
        hints.insert(0, (th.g.key_updown.into(), "scroll".into()));
        count = format!("{} of {}", top + h, rows.len());
    }
    let drawn = frame(f, area, v, hints, count);
    f.render_widget(top::title(p, nav.clock, w, th), who);
    f.render_widget(Paragraph::new(rows[top..].to_vec()), text);
    drawn
}

/// The field's line: `  Find: text▏`. A filter wider than the line shows its end,
/// where the typing is.
fn find_field(th: &Theme, filter: &str, w: usize) -> Line<'static> {
    let g = &th.g;
    let room = w.saturating_sub("  Find: ".len() + g.cursor.width());
    let mut shown: Vec<char> = vec![];
    let mut used = 0;
    for c in filter.chars().rev() {
        let cw = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
        if used + cw > room {
            break;
        }
        used += cw;
        shown.push(c);
    }
    let shown: String = shown.into_iter().rev().collect();
    Line::from(vec![
        Span::styled("  Find: ", Style::new().fg(th.meta)),
        Span::styled(shown, Style::new().fg(th.value)),
        Span::styled(g.cursor, Style::new().fg(th.accent)),
    ])
}

/// D21: the field stays, and the list says what find reads.
fn no_match(th: &Theme, nav: &Nav, w: usize) -> Vec<Line<'static>> {
    let none = format!("No agent matches \"{}\".", nav.filter.trim());
    let reads = "Find reads the session, name, project, folder, title, state word and last line.";
    [none.as_str(), reads]
        .iter()
        .flat_map(|t| wrap(t, w.saturating_sub(2)))
        .map(|l| Line::styled(format!("  {l}"), Style::new().fg(th.meta)))
        .collect()
}

/// The field's key bar (D19). `move` only with a row to move to (D21).
pub fn find_hints(g: &Glyphs, any: bool) -> Vec<(String, String)> {
    let mut ks = chrome::pairs(&[("Enter", "keep")]);
    if any {
        ks.push((g.key_updown.into(), "move".into()));
    }
    ks.extend(chrome::pairs(&[("F1", "keys"), ("esc", "clear")]));
    ks
}

// ------------------------------------------------ the return trip (D9, D20)

/// For how long an Enter opens no pane once the board is back from a question that got an answer: one press too many would
/// open it, and the next could allow what waits there.
const AFTER_ANSWER_MS: u64 = 2000;

/// A return-trip note that reports success stays this long (D9).
pub const NOTE_TTL: Duration = Duration::from_secs(5);
/// D8's note on `a`, unchanged by D20.
const SHORT_NOTE: Duration = Duration::from_secs(2);

/// A footer note. `ttl: None` stays until a key. `failed`: a failure or a refusal, which
/// [`note_lines`] draws as one.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub text: String,
    pub at: Instant,
    pub ttl: Option<Duration>,
    pub failed: bool,
}

impl Note {
    pub fn timed(text: String, ttl: Duration, now: Instant) -> Self {
        Self {
            text,
            at: now,
            ttl: Some(ttl),
            failed: false,
        }
    }

    /// A failure or a refusal, which stays until a key (D20).
    pub fn failed(text: String, now: Instant) -> Self {
        Self {
            text,
            at: now,
            ttl: None,
            failed: true,
        }
    }

    pub fn gone(&self, now: Instant) -> bool {
        self.ttl.is_some_and(|t| now.saturating_duration_since(self.at) >= t)
    }
}

/// A debug build or a cargo run reads none of the caller's tmux (#1089): the first
/// refusal puts its line on the footer until a key, once per run. Whether it did.
pub fn note_guard(note: &mut Option<Note>, now: Instant) -> bool {
    let Some(t) = crate::data::guard_note() else { return false };
    *note = Some(Note {
        text: t.to_string(),
        at: now,
        ttl: None,
        failed: false,
    });
    true
}

/// A hook problem, `why`'s sentence, goes on the footer as a failure, its reason in the log, until a key,
/// once per run and never over another note; `why` is asked only while it may go. The board has two,
/// each with its own `told`: the first hook folder the store refuses
/// ([`crate::hook::refused_dir`], #1921) and the first hook log or `.live` (#1954), `subagents/`
/// folder or meta file (#1984) or transcript (#2026) a fetch could not read, or `@cockpit_subs`
/// that is not a count (#2029) ([`Snapshot::unread`]). `told`: whether it went. Whether it went
/// now.
fn note_hooks(note: &mut Option<Note>, told: &mut bool, why: impl FnOnce() -> Option<Refused>, now: Instant) -> bool {
    if *told || note.is_some() {
        return false;
    }
    let Some(why) = why() else {
        return false;
    };
    *told = true;
    log(&format!("cockpit-tui: board: hooks: {why}"));
    *note = Some(Note::failed(format!("cockpit: {}", why.shown()), now));
    true
}

/// [`note_hooks`]'s sentence for a file about subagents that a fetch could not read.
fn subs_missing(why: String) -> Refused {
    Refused::see_log(why, "some subagents may be missing here")
}

/// The failure note for `no`, `p`'s refusal at a key press, its exact reason in the log. It names a pane by its
/// id until [`named`].
fn told(p: &Pane, no: &Refused) -> String {
    log(&format!("cockpit-tui: board: {} {}: {no}", p.id, p.wher));
    format!("cockpit: {}", no.shown())
}

/// `text` with each pane id of `ps` as its row names it ([`row_label`]).
fn named(text: &str, ps: &[Pane], g: &Glyphs) -> String {
    let mut parts = text.split('%');
    let mut out = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let (id, rest) = part.split_at(part.find(|c: char| !c.is_ascii_digit()).unwrap_or(part.len()));
        match ps.iter().find(|p| !id.is_empty() && p.id.strip_prefix('%') == Some(id)) {
            Some(p) => out.push_str(&row_label(p, ps, g, false, usize::MAX)),
            None => out.push_str(&format!("%{id}")),
        }
        out.push_str(rest);
    }
    out
}

/// `cockpit-tui label --row`: agent `id` as its row names it, for a note of `scripts/cockpit-board`. `None` for a pane
/// that is no agent's, and why when there is no list to name it from.
pub(crate) fn row_name(id: &str) -> Result<Option<String>, String> {
    let ps = crate::data::list_panes()?;
    Ok(ps
        .iter()
        .find(|p| p.id == id)
        .map(|p| row_label(p, &ps, &Theme::load().g, false, usize::MAX)))
}

/// A key pressed under a note: `(the note goes, the key still runs)`. A sticky
/// note goes on any key, which also does its job, except `esc` (D20).
pub fn note_key(n: &Note, code: KeyCode) -> (bool, bool) {
    if n.ttl.is_some() {
        return (false, true);
    }
    (true, code != KeyCode::Esc)
}

/// `cockpit-tui board [--select %N] [--said <file> | --failed <file>]`, each at most once. The
/// flag says which kind the note is (#2613), so a wrapper from another build, whose flag this
/// board does not have, is refused and never misread.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Opts {
    pub select: Option<String>,
    pub note: Option<Handed>,
}

/// The note file the wrapper hands over, by its flag.
#[derive(Clone, Debug, PartialEq)]
pub enum Handed {
    Said(PathBuf),
    Failed(PathBuf),
}

/// The popup's rows at its opening and the window's, as scripts/key-popup hands them over: `<popup>/<window>`.
fn popup_rows(v: Option<&str>) -> Option<(u16, u16)> {
    let (popup, window) = v?.split_once('/')?;
    Some((popup.parse().ok()?, window.parse().ok()?))
}

/// A tmux pane id as `#{pane_id}` prints it: `%` and digits.
pub fn is_pane_id(s: &str) -> bool {
    s.strip_prefix('%')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The refusal of a value [`is_pane_id`] turns down: `<value> is no pane id, so <lost>`, each
/// control character of the value, a newline too, a space ([`crate::pick::spaced`]), so it stays one
/// line. The shape of lib/pane.sh's `pane_refusal`, which docs/reference/states.md (Hooks) writes
/// once; the caller puts its `<who>: ` before it where its line has one.
pub fn pane_refusal(value: &str, lost: &str) -> String {
    let value = crate::pick::spaced(value);
    format!("{value} is no pane id, so {lost}")
}

pub fn opts(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let v = it.next().ok_or(format!("{a} needs a value"))?;
        match a.as_str() {
            "--select" if o.select.is_none() && is_pane_id(v) => o.select = Some(v.clone()),
            "--select" => return Err(format!("--select takes one pane id like %3, not [{v}]")),
            "--said" if o.note.is_none() && !v.is_empty() => o.note = Some(Handed::Said(v.into())),
            "--failed" if o.note.is_none() && !v.is_empty() => o.note = Some(Handed::Failed(v.into())),
            "--said" | "--failed" => return Err("board takes one file, with --said or --failed".into()),
            _ => return Err(format!("board takes only --select %N and --said or --failed <file>, not [{a}]")),
        }
    }
    Ok(o)
}

/// D5 on open, as an index into `ps`: the pane asked for, else the first
/// `!`, else the client's pane, else the first row.
pub fn open_sel(ps: &[Pane], want: Option<&str>, active: &str) -> usize {
    let at = |f: &dyn Fn(&Pane) -> bool| ps.iter().position(f);
    want.and_then(|w| at(&|p| p.id == w))
        .or_else(|| at(&|p| needs(p)))
        .or_else(|| at(&|p| p.id == active))
        .unwrap_or(0)
}

pub const STATE_HEAD: &str = "cockpit-board-state 1";
pub const STATE_MAX: u64 = 64 * 1024;
/// One line of the wrapper's; far over any message it writes.
pub const NOTE_MAX: u64 = 4 * 1024;

/// What `board.state` version 1 keeps, each line optional: the selection, whether the done agents show and
/// whether the agent's screen does, then the kept find filter (D7).
/// A board before #3281 also wrote `fold <session>` lines, which are read and dropped: the owner's saved
/// state still loads.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Saved {
    pub sel: Option<String>,
    /// `done show`: the agents under the done line show
    pub done: bool,
    /// `live show`: the agent's screen shows
    pub live: bool,
    pub filter: Option<String>,
}

/// `board.state` in [`crate::store::state_root`]; `None` with no state
/// folder, where the board keeps no state (#1597).
pub fn state_path() -> Option<std::path::PathBuf> {
    let var = |k| std::env::var(k).ok();
    Some(crate::store::state_root(var("XDG_STATE_HOME").as_deref(), var("HOME").as_deref())?.join("board.state"))
}

pub fn state_text(s: &Saved) -> String {
    let mut b = format!("{STATE_HEAD}\n");
    if let Some(p) = &s.sel {
        b.push_str(&format!("sel {p}\n"));
    }
    if s.done {
        b.push_str("done show\n");
    }
    if s.live {
        b.push_str("live show\n");
    }
    if let Some(t) = &s.filter {
        b.push_str(&format!("filter {t}\n"));
    }
    b
}

/// A kept filter as its line holds it: one line, no control character, as
/// long as the field takes, and more than spaces.
fn filter_text(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= FILTER_MAX && !s.chars().any(char::is_control)
}

/// A session name as a `fold` line holds it: one line, no control character.
fn fold_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)
}

/// Strict: the head, then known `key value` lines, each in its place.
pub fn parse_state(body: &str) -> Result<Saved, String> {
    let body = body.strip_suffix('\n').ok_or("cut short")?;
    let mut lines = body.split('\n');
    if lines.next() != Some(STATE_HEAD) {
        return Err("not a version 1 state file".into());
    }
    let mut s = Saved::default();
    for l in lines {
        match l.split_once(' ') {
            Some(("sel", p)) if s.sel.is_none() && !s.done && !s.live && s.filter.is_none() && is_pane_id(p) => s.sel = Some(p.to_string()),
            Some(("fold", n)) if s.filter.is_none() && fold_name(n) => {}
            Some(("done", "show")) if !s.done && !s.live && s.filter.is_none() => s.done = true,
            Some(("live", "show")) if !s.live && s.filter.is_none() => s.live = true,
            Some(("filter", t)) if s.filter.is_none() && filter_text(t) => s.filter = Some(t.to_string()),
            _ => return Err(format!("a bad line [{}]", l.chars().take(40).collect::<String>())),
        }
    }
    Ok(s)
}

/// A small regular file's text, at most `max` bytes: no symlink, no FIFO, checked before the
/// open and again on the open file. The panel's files and the layout saves (#1691) are read so too.
pub(crate) fn read_small(path: &std::path::Path, max: u64) -> Result<String, String> {
    use std::io::Read;
    let small = |m: &std::fs::Metadata| m.is_file() && m.len() <= max;
    if !std::fs::symlink_metadata(path).is_ok_and(|m| small(&m)) {
        return Err("not a small regular file".into());
    }
    let (f, m) = crate::store::open_unfollowed(path).map_err(|e| e.to_string())?;
    if !small(&m) {
        return Err("not a small regular file".into());
    }
    let mut body = String::new();
    f.take(max).read_to_string(&mut body).map_err(|e| e.to_string())?;
    Ok(body)
}

/// `Ok(None)`: no file yet, which is a fresh board and no note.
pub fn read_state(path: &std::path::Path) -> Result<Option<Saved>, String> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        _ => {}
    }
    parse_state(&read_small(path, STATE_MAX)?).map(Some)
}

pub fn write_state(path: &std::path::Path, s: &Saved) -> std::io::Result<()> {
    write_own(path, state_text(s).as_bytes())
}

/// `text` as a file of this user alone. It is created new beside `path` with `O_NOFOLLOW`, mode 0600, then renamed over
/// it: a rename replaces a symlink rather than following it.
pub(crate) fn write_own(path: &std::path::Path, text: &[u8]) -> std::io::Result<()> {
    write_new(path, text, false)
}

/// [`write_own`], with the text on the disk before the file has its name, and the name in its folder after: a power
/// cut then leaves the text of before or this one, never an empty file. It costs some milliseconds.
pub(crate) fn write_own_flushed(path: &std::path::Path, text: &[u8]) -> std::io::Result<()> {
    write_new(path, text, true)?;
    match path.parent() {
        Some(d) => std::fs::File::open(d)?.sync_all(),
        None => Ok(()),
    }
}

fn write_new(path: &std::path::Path, text: &[u8], flush: bool) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    if let Some(d) = path.parent() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(d)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".new.{}", std::process::id()));
    let tmp = std::path::PathBuf::from(tmp);
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(0o600)
        .open(&tmp)?;
    let flushed = |f: &std::fs::File| if flush { f.sync_all() } else { Ok(()) };
    let r = f
        .write_all(text)
        .and_then(|_| flushed(&f))
        .and_then(|_| std::fs::rename(&tmp, path));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// The note file's one line, cleaned by [`crate::pick::clean`]; `Ok(None)` when empty.
pub fn read_note(path: &std::path::Path) -> Result<Option<String>, String> {
    let body = read_small(path, NOTE_MAX)?;
    let line = match body.split_once('\n') {
        Some((l, "")) => l,
        Some(_) => return Err("more than one line".into()),
        None if body.is_empty() => "",
        None => return Err("cut short".into()),
    };
    let line = crate::pick::clean(line);
    let line = line.trim();
    Ok((!line.is_empty()).then(|| line.to_string()))
}

/// The tile a pane id sits on, `0` when it is gone.
fn tile_of(ps: &[Pane], id: &str) -> usize {
    ps.iter().position(|p| p.id == id).unwrap_or(0)
}

/// The agent after a kill of `ps[i]`: the next one on screen, or the one before the last. `None` when it was alone. One
/// that is done now goes under the done line of the board that opens, so it counts only where those show.
fn after_kill(ps: &[Pane], nav: &Nav, list: bool, i: usize) -> Option<String> {
    let rows = if list {
        nav.rows(ps)
    } else {
        (0..ps.len()).map(Row::Agent).collect()
    };
    let shown = |p: &Pane| nav.open() || nav.filtering() || part_of(p, false) != Part::Done;
    let on = |r: &Row| match r {
        Row::Agent(k) if *k == i || shown(&ps[*k]) => Some(*k),
        _ => None,
    };
    let ks: Vec<usize> = rows.iter().filter_map(on).collect();
    let at = ks.iter().position(|&k| k == i)?;
    let k = ks.get(at + 1).or_else(|| ks.get(at.checked_sub(1)?))?;
    Some(ps[*k].id.clone())
}

/// The list selection as a pane id, also when a filter keeps no row. `ps` is never empty here.
fn sel_id(ps: &[Pane], nav: &Nav) -> String {
    let p = nav.pane(ps).or_else(|| ps.iter().find(|p| p.id == nav.sel));
    p.unwrap_or(&ps[0]).id.clone()
}

// #228: the one place `i` opens a view. `None` keeps the board open: the info
// screen is drawn in-process, over the selected tile (#252).
fn info(_id: &str) -> Option<String> {
    None
}

// ------------------------------------------------ extra actions and the confirm (D8, D18)

/// What `s` and `S` say where nothing is left to mark.
const NONE_UNSEEN: &str = "nothing here that you have not seen";

/// How long the board shows an agent's screen (`w`) before that counts as a look at its answer, so that a walk through
/// the list marks none.
const LOOK: Duration = Duration::from_secs(2);

/// The answers that the person looked at on this board (#3482).
#[derive(Default)]
struct Looked {
    /// each pane and its mark, so that a read from before the write doesn't bring the mark back
    marks: Vec<(String, u64)>,
    /// the agent whose screen shows, and since when
    screen: Option<(String, Instant)>,
}

impl Looked {
    /// The person looked at the agents `ids`: their marks go, here at once and in tmux. Only the mark the board showed goes
    /// there, as a newer one is of an answer that came since.
    fn at(&mut self, ps: &mut [Pane], ids: &[String]) {
        let mut call: Vec<String> = Vec::new();
        for p in ps.iter_mut().filter(|p| ids.contains(&p.id)) {
            let Some(mark) = p.unseen.take() else { continue };
            let opt = crate::hook::plugins::unseen::UNSEEN;
            let when = format!("#{{==:#{{{opt}}},{mark}}}");
            let unset = format!("set-option -pqu -t {} {opt}", p.id);
            call.extend(["if-shell", "-F", "-t", &p.id, &when, &unset, ";"].map(String::from));
            self.marks.push((p.id.clone(), mark));
        }
        if call.pop().is_none() {
            return;
        }
        // beside the board, as tmux can take its time. A mark that stays comes up on the next board
        std::thread::spawn(move || {
            let call: Vec<&str> = call.iter().map(String::as_str).collect();
            if let Err(e) = crate::data::tmux_write_said(&call) {
                log(&format!("board could not mark an answer as seen: {e}"));
            }
        });
    }

    /// The panes of a new read, without the marks that are on their way out.
    fn keep(&self, ps: &mut [Pane]) {
        for p in ps {
            if p.unseen
                .is_some_and(|m| self.marks.iter().any(|(id, mark)| *id == p.id && *mark == m))
            {
                p.unseen = None;
            }
        }
    }

    /// The screen of agent `id` is on the board at `now`, or none is: whether it has been for [`LOOK`], with someone there, by
    /// their last key or tap on this board at `key`.
    fn shows(&mut self, id: Option<&str>, now: Instant, key: Instant) -> bool {
        if self.screen.as_ref().map(|(s, _)| s.as_str()) != id {
            self.screen = id.map(|id| (id.to_string(), now));
        }
        let there = now.duration_since(key).as_secs() < crate::hook::plugins::unseen::AT_KEYS;
        there && self.screen.as_ref().is_some_and(|(_, at)| now.duration_since(*at) >= LOOK)
    }
}

/// One board action beyond the key table: a key on an agent that exits with
/// `<verb> %N` for the wrapper to run, or for a whole session where [`Extra::all`] is set.
pub struct Extra {
    pub key: char,
    /// the footer's verb, and `y`'s on the confirm
    pub label: &'static str,
    /// the `?` help row
    pub help: &'static str,
    /// the action line's verb, `[a-z]+` as `cockpit-board` checks it
    pub verb: &'static str,
    /// the question naming the target, the one place each key's question lives, with what a yes
    /// to it covers; `None` writes the action at once, and `Err` is the note of a refusal the
    /// key press already knows, with nothing written (#2671)
    pub confirm: fn(&Pane) -> Result<Option<ConfirmAsk>, String>,
    /// #2880: what `confirm` reads off the disk or tmux, as `m`'s and `R`'s read the accounts and
    /// `x`'s what runs in the pane (#2978): the board then runs it on a thread of its own ([`read_on_thread`]) and opens the
    /// confirm at once ([`Confirm::reading`]), so a folder that gives no answer freezes no key;
    /// `None` runs it on the key press
    pub reads: Option<&'static str>,
    /// `$COCKPIT_ACTION.expect`, for the wrapper to check the target against, or why it cannot be
    /// read ([`expected`]). With `reads` it is read on that thread too, before the question (#2986).
    pub expect: Option<ExpectRead>,
    /// whether the agent is offered the key at all: the footer lists it, and
    /// the key acts, only where this holds (#301)
    pub offered: fn(&Pane) -> bool,
    /// the note when the key is pressed where it is not offered
    pub not_here: &'static str,
    /// #2671: the key for a whole session, given the session, its panes in list order and the pane
    /// the board was opened from: the question for all of them, with the panes a yes acts on
    /// ([`ConfirmAsk::targets`]), or the note of a refusal. The board runs it off the key loop
    /// ([`read_on_thread`]). `None` for a key that acts on one agent only.
    pub all: Option<SessionRead>,
}

/// [`Extra::expect`]'s read of an agent: the value, or the note when it cannot be read.
pub type ExpectRead = fn(&Pane) -> Result<String, String>;

/// #2671: [`Extra::all`]'s read: the session, its panes in list order and the opener's pane id,
/// to the session's question and the panes a yes acts on.
pub type SessionRead = fn(&str, Vec<Pane>, &str) -> Asked;

// #228: the board's extra actions. A key here must not clash with KEYS, D6's
// keys, D7's `/` or D8's `a`; the wrapper's arms live under `# #228 verbs` in
// scripts/cockpit-board, which ends the loop on a verb it does not know.
pub static EXTRAS: &[Extra] = &[
    Extra {
        key: 'x',
        label: "kill",
        help: "kill it, asks first; close its pane if it has ended",
        verb: "kill",
        // #301: the pane dies, never the window, so the question names the pane, by its label (#1407)
        confirm: kill_ask,
        // `%N @W`: ids, never the name, as agent windows tend to share one
        // (`claude`). The pane must still be in the window the person saw; and
        // a wrapper from before #301, which kills the window, reads no `@W` here
        // and refuses rather than kill more than was asked.
        expect: Some(|p| Ok(format!("{} {}", p.id, p.win))),
        offered: |_| true,
        not_here: "",
        reads: Some("what runs in the pane"),
        all: None,
    },
    Extra {
        key: 'o',
        label: "resume",
        help: "resume an ended one in a new pane",
        verb: "resume",
        confirm: resume_ask,
        // the session the row showed; the wrapper resumes only if the pane holds it still
        expect: Some(|p| Ok(p.sess.clone())),
        offered: resumable,
        not_here: "resume is for an ended agent with a session id",
        reads: Some("its last claude"),
        all: None,
    },
    Extra {
        key: 'm',
        label: "switch",
        help: "switch it to the next open account",
        verb: "switch",
        confirm: switch_ask,
        // the account the tile showed and the claude that ran: `accounts switch --seen` leaves a
        // pane that has moved off the account since, as after a switch tmux answered late (#2695),
        // or runs another claude, which the question was not about (#2986). No account, no value.
        expect: Some(|p| match p.account.as_ref().filter(|a| *a != crate::data::accounts::UNSEEN) {
            Some(a) => Ok(format!("{a}:{}", crate::data::claude_id(p))),
            None => Err(told(p, &crate::fleet::no_account(p))),
        }),
        offered: switchable,
        not_here: "switch needs a claude with no turn or subagent running",
        reads: Some("the accounts"),
        all: None,
    },
    Extra {
        key: 'R',
        label: "restart",
        help: "restart it, or all idle ones in its session; asks first",
        verb: "restart",
        confirm: restart_ask,
        // #2671: the claude the row showed ([`data::claude_id`](crate::data::claude_id)): `resume restart
        // --seen` leaves a pane that runs another claude since
        expect: Some(|p| Ok(crate::data::claude_id(p))),
        offered: restartable,
        not_here: "restart needs a claude with a session and no turn or subagent running",
        reads: Some("the accounts"),
        all: Some(session_restart_ask),
    },
];

/// The note for an agent `p` whose pane was closed while the question was open.
fn closed(p: &Pane) -> String {
    let said = format!("nothing done, {} is closed already", p.id);
    told(p, &Refused::new("its pane is gone", said))
}

/// #2978: `x`'s question ([`crate::kill::pane`]).
fn kill_ask(p: &Pane) -> Result<Option<ConfirmAsk>, String> {
    let read = crate::kill::pane(&p.id);
    let (a, _) = read
        .map_err(|why| told(p, &Refused::new(why, "nothing closed, tmux didn't answer. Try again")))?
        .ok_or_else(|| closed(p))?;
    Ok(Some(ConfirmAsk {
        title: (a.title(), a.fact.clone()),
        text: a.say(),
        lost: a.lost.clone(),
        kill: Some(a),
        yes: None,
        targets: None,
    }))
}

/// #301: `o` is offered on an ended agent whose @cockpit_session is a session id. Not
/// while the pane is bound to a job (#448): its session is then the job's, not the pane's.
pub fn resumable(p: &Pane) -> bool {
    p.ended && p.job.is_empty() && is_session_id(&p.sess)
}

/// #3043: `o`'s confirm: a question unless the trace that the hooks of the claude that ended left on
/// the pane says it ran in no sandbox ([`ran_apart`](crate::data::ran_apart)), as the resume starts
/// the next one outside. `resume command` asks the same of its own read, and refuses without the yes.
fn resume_ask(p: &Pane) -> Result<Option<ConfirmAsk>, String> {
    let read = crate::layout::pane_read("sandbox read", &p.id, "#{@cockpit_sandboxed}");
    let trace = read.map_err(|why| told(p, &Refused::new(why, crate::resume::NO_ANSWER)))?;
    let why = trace.as_deref().and_then(crate::data::ran_apart);
    Ok(why.map(|why| ConfirmAsk {
        title: Default::default(),
        text: format!("{why}. The new Claude would run outside one, with your full access. Resume anyway?"),
        lost: String::new(),
        kill: None,
        yes: Some("sandbox".into()),
        targets: None,
    }))
}

/// #1725: `m` is offered on a claude ([`is_claude`](crate::data::agentid::is_claude)) that
/// [`Pane::busy`] does not hold for a person (#2671), the one rule `accounts switch` moves a pane
/// by: free, or doubted, which [`switch_ask`] asks about. Subagents not read yet (#2876) hold
/// nothing here, as the hook's count of them may be stale: the question's own read decides.
pub fn switchable(p: &Pane) -> bool {
    let held = |p: &Pane| matches!(p.busy(Asker::Person { yes: Yes::default() }), Verdict::Busy(_));
    crate::data::agentid::is_claude(&p.cmd, true)
        && !match p.subs_unread {
            Some(_) => held(&Pane { subs_n: 0, ..p.clone() }),
            None => held(p),
        }
}

/// Why a read of a pane that a key acts on found nothing to act on.
const NO_AGENT: &str = "it is gone or runs no agent";

/// #2671: `m`'s confirm: [`ask_before_restart`] with the pane's draft mark
/// ([`crate::fleet::draft_now`], #2673) and the switch's own first pick for the pane
/// ([`crate::fleet::restarts`]). A pane whose subagents the board has not read yet (#2876) is asked of its own
/// read ([`agent_at`](crate::data::agent_at)), whose subagents are read whole, and refused with a
/// note that says why when the accounts cannot be read or that read finds no agent there.
pub fn switch_ask(p: &Pane) -> Result<Option<ConfirmAsk>, String> {
    let loses = || crate::fleet::restarts(&p.id);
    let draft = || crate::fleet::draft_now(&p.id);
    if p.subs_unread.is_none() {
        return Ok(ask_before_restart(p, loses, draft));
    }
    let found = crate::data::accounts::read().map_err(|why| told(p, &Refused::accounts_unread(crate::data::Act::Switch, why)))?;
    let (own, _, _) = crate::data::agent_at(&p.id, &found.accounts)
        .map_err(|why| told(p, &Refused::no_answer(crate::data::Act::Switch, why)))?
        .ok_or_else(|| told(p, &Refused::gone(&p.id, NO_AGENT)))?;
    Ok(ask_before_restart(&own, loses, draft))
}

/// #2671: the owner's words for a background command a restart would lose track of, which `m`'s
/// question and `R`'s both say (2026-12-24).
const BG_LOST: &str = "A background command may still be running. Claude would lose track of it.";

/// #2671: `m`'s question, when `loses` says the switch would restart the pane, for a restart that
/// starts a new session without its conversation (#2902), or resumes it without something that
/// changes it, for a claude [`Pane::busy`] doubts, as a background command of it may still run (the owner's words,
/// 2026-12-24), or whose draft mark `draft` says holds unsent or queued text or may (#2673: the
/// owner's rule that `m` asks when such text may be lost). It names what may be lost, and a yes
/// covers just that ([`Yes::words`], [`Exit::yes`]): `cockpit-board` passes each word to
/// `accounts switch` as `--yes=<word>`. A switch through the account mod ends nothing and asks nothing.
pub(crate) fn ask_before_restart(
    p: &Pane,
    loses: impl FnOnce() -> Option<crate::fleet::Loses>,
    draft: impl FnOnce() -> Draft,
) -> Option<ConfirmAsk> {
    let doubt = matches!(p.busy(Asker::Person { yes: Yes::default() }), Verdict::Ask(_));
    let draft = draft();
    let loses = loses()?;
    let yes = Yes {
        text: draft != Draft::Empty,
        background: doubt,
        conversation: loses.conversation.is_some(),
        dropped: !loses.dropped.is_empty(),
    };
    let words = yes.words()?;
    let mut text = Vec::new();
    if let Some(why) = loses.conversation {
        text.push(format!("The new Claude would start without this conversation: {why}."));
    }
    if yes.dropped {
        text.push(format!("It resumes without {}.", loses.dropped.join(", ")));
    }
    let more = match (doubt, draft) {
        (false, Draft::Empty) => None,
        (true, Draft::Empty) => Some(BG_LOST),
        (true, _) => {
            Some("Unsent or queued text may be lost, and Claude would lose track of a background command that may still be running.")
        }
        (false, Draft::Typed) => Some("Unsent or queued text would be lost."),
        (false, _) => Some("It may have unsent or queued text."),
    };
    text.extend(more.map(String::from));
    text.push("Restart anyway?".into());
    let text = text.join(" ");
    Some(ConfirmAsk {
        title: Default::default(),
        text,
        lost: String::new(),
        kill: None,
        yes: Some(words),
        targets: None,
    })
}

/// #2671: `R` is offered where `m` is ([`switchable`]: a claude [`Pane::busy`] does not hold for
/// a person, a doubted one asked about), on a pane that holds a session id and is bound to no job
/// (#448), whose session `resume restart` resumes.
pub fn restartable(p: &Pane) -> bool {
    switchable(p) && p.job.is_empty() && is_session_id(&p.sess)
}

/// #2671: `R`'s confirm: [`ask_before_resume`] with the pane's draft mark
/// ([`crate::fleet::draft_now`]) and what its resume starts it without that changes its session,
/// read once after the key press, off the key loop ([`Extra::reads`], [`resume_changes`]). A pane
/// that cannot be read, one in a sandbox, one with a bill a restart could not make again and flags a save cannot pass again
/// are refused there, with the reason as the note. It asks of that read's pane, whose subagents are read whole,
/// never of the board's, whose may not be read yet (#2876). Only the line on what the agent does is the board's.
/// The rest `resume restart` refuses (its session in another pane, the account, the start folder,
/// the transcript) comes back after `y` as its own line.
pub fn restart_ask(p: &Pane) -> Result<Option<ConfirmAsk>, String> {
    let (ask, _) = restart_read_ask(p).map_err(|r| told(p, r.no()))?;
    Ok(Some(ConfirmAsk {
        text: crate::kill::doing(&Theme::load(), p),
        ..ask
    }))
}

/// #2671: `R`'s read of `p` at the key press, for one pane and a whole session alike: its question
/// ([`ask_before_resume`]) and the draft mark it read, or why no yes would restart it.
fn restart_read_ask(p: &Pane) -> Result<(ConfirmAsk, Draft), Refusal> {
    let (own, changes) = resume_changes(&p.id)?;
    let draft = crate::fleet::draft_now(&p.id);
    Ok((ask_before_resume(&own, draft, changes), draft))
}

/// #2671: why `R` refuses a pane at the key press, by the kind a session's question counts it as.
#[derive(Clone, Debug, PartialEq)]
enum Refusal {
    /// the pane, its tmux row or the accounts could not be read
    Unreadable(Refused),
    /// a restart could not bill it again as it is ([`bill_again`](crate::fleet::bill_again), #2868)
    Billed(Refused),
    /// flags a restart cannot pass again
    Flags(Refused),
    /// its claude runs in a sandbox ([`APART`](crate::data::agents::APART), #3037)
    Sandbox(Refused),
}

impl Refusal {
    fn no(&self) -> &Refused {
        match self {
            Self::Unreadable(no) | Self::Billed(no) | Self::Flags(no) | Self::Sandbox(no) => no,
        }
    }
}

/// #2671: the agents that `R` for a session leaves alone, one and many of a kind, in the order its question counts them.
/// [`session_restart_ask`] counts by index.
const SKIPS: [(&str, &str); 9] = [
    ("busy agent", "busy agents"),
    ("agent without a session cockpit knows", "agents without a session cockpit knows"),
    ("agent with typed text", "agents with typed text"),
    (
        "agent that may run a background command",
        "agents that may run a background command",
    ),
    (
        "agent that would lose part of its session",
        "agents that would lose part of their sessions",
    ),
    (
        "agent with a bill a restart can't make again",
        "agents with a bill a restart can't make again",
    ),
    ("agent with flags cockpit can't pass on", "agents with flags cockpit can't pass on"),
    ("agent in a sandbox", "agents in a sandbox"),
    ("agent that cockpit can't read", "agents that cockpit can't read"),
];

/// #2671: `R` for the whole `session`: one question that restarts every idle claude of
/// `panes` (the session's panes as the list holds them, in its order), one at a time, the opener
/// (the pane the board was opened from) last, as its restart ends the board. Each pane is read by
/// the row's own check ([`restart_read_ask`]), and one whose row R would ask about more than
/// unsent text is skipped and counted ([`SKIPS`]): busy, without a session cockpit knows (no
/// session id, or bound to a job), with typed text (a draft mark of 1), that may run a background
/// command, would lose part of its session, with a bill a restart can't make again, with flags cockpit can't pass on, in a sandbox, unreadable.
/// The first unreadable one is named with its reason, and each skip with a reason is logged. A
/// pane whose draft mark cannot tell goes in with a yes to that text, named in the question. Panes
/// that run no claude are not counted. `Err` is the note when nothing is left to restart, or when
/// the panes' claudes or yes words would not fit one `.expect` or `.yes` line
/// ([`EXPECT_MAX`](crate::panel::action::EXPECT_MAX)).
pub fn session_restart_ask(session: &str, panes: Vec<Pane>, opener: &str) -> Asked {
    use crate::panel::action::EXPECT_MAX;
    let mut skipped = [0usize; SKIPS.len()];
    let (mut targets, mut unmarked, mut unread, mut last) = (vec![], vec![], vec![], None);
    for p in &panes {
        if p.ended || !crate::data::agentid::is_claude(&p.cmd, true) {
            continue;
        }
        if !restartable(p) {
            // an idle claude R cannot resume: no session id, or the pane shows a job's
            skipped[usize::from(switchable(p))] += 1;
            continue;
        }
        // the claude `resume restart --seen` checks: a pane id the wrapper takes and a process id
        let read = if !is_pane_id(&p.id) || p.pid.is_empty() || !p.pid.bytes().all(|b| b.is_ascii_digit()) {
            let why = format!("tmux gave no pane id and process id for it: {:?} {:?}", p.id, p.pid);
            Err(Refusal::Unreadable(Refused::front_unknown(crate::data::Act::Restart, &p.id, why)))
        } else {
            // with the claude, so the yes is for the one the question is about (#2986)
            restart_read_ask(p).map(|(ask, draft)| (crate::data::claude_id(p), ask, draft))
        };
        let (id, ask, draft) = match read {
            Ok(read) => read,
            Err(r) => {
                log(&format!("cockpit-tui: board: R on {session} skips {}: {}", p.wher, r.no()));
                skipped[match r {
                    Refusal::Billed(_) => 5,
                    Refusal::Flags(_) => 6,
                    Refusal::Sandbox(_) => 7,
                    Refusal::Unreadable(why) => {
                        unread.push(format!("{}: {why}", p.wher));
                        8
                    }
                }] += 1;
                continue;
            }
        };
        let words = ask.yes.as_deref().unwrap_or_default();
        let kind = if draft == Draft::Typed {
            Some(2)
        } else if words.contains("background") {
            Some(3)
        } else if words.contains("dropped") {
            Some(4)
        } else {
            None
        };
        if let Some(k) = kind {
            skipped[k] += 1;
            continue;
        }
        // what is left to say yes to is unsent text a mark cannot tell of
        if ask.yes.is_some() {
            unmarked.push(p.wher.clone());
        }
        let t = Target {
            pane: p.id.clone(),
            expect: Some(id),
            yes: ask.yes,
        };
        if p.id == opener {
            last = Some(t);
        } else {
            targets.push(t);
        }
    }
    targets.extend(last);
    let kinds: Vec<String> = SKIPS
        .iter()
        .zip(skipped)
        .filter(|(_, n)| *n > 0)
        .map(|((one, many), n)| format!("{n} {}", if n == 1 { one } else { many }))
        .collect();
    let mut skip = match kinds.as_slice() {
        [first @ .., last] if !first.is_empty() => format!("{} and {last}", first.join(", ")),
        _ => kinds.concat(),
    };
    // the row's R says why a pane cannot be read: so does the session's, for the first
    match unread.as_slice() {
        [] => {}
        [one] => skip.push_str(&format!(" ({one})")),
        [one, rest @ ..] => skip.push_str(&format!(" ({one}, and {} more in the log)", rest.len())),
    }
    let n = targets.len();
    if n == 0 {
        return Err(if skip.is_empty() {
            format!("cockpit: nothing to restart in {session}, no Claude runs there")
        } else {
            format!("cockpit: nothing to restart in {session}: {skip}")
        });
    }
    let lost = match unmarked.as_slice() {
        [] => crate::kill::UNSENT.to_string(),
        [a] => format!("Can't tell if {a} has unsent text: it would be lost."),
        [a, b] => format!("Can't tell if {a} and {b} have unsent text: it would be lost."),
        [a, b, rest @ ..] => format!("Can't tell if {a}, {b} and {} more have unsent text: it would be lost.", rest.len()),
    };
    let text = if skip.is_empty() {
        String::new()
    } else {
        let are = if skipped.iter().sum::<usize>() == 1 { "is" } else { "are" };
        format!("{skip} {are} left alone.")
    };
    let exit = exit_for("restart", &targets);
    let over = |s: &Option<String>| s.as_ref().is_some_and(|s| s.len() > EXPECT_MAX);
    if over(&exit.expect) || over(&exit.yes) {
        return Err(format!("cockpit: {n} agents are too many at once. Find fewer with /, then press R"));
    }
    Ok(Some(ConfirmAsk {
        // [`land`] knows if a filter is on
        title: Default::default(),
        text,
        lost,
        kill: None,
        yes: None,
        targets: Some(targets),
    }))
}

/// #2671: what a resume of pane `pane`'s claude starts it without that changes its session, by the
/// restart's own read of the pane ([`restart_read`](crate::data::restart_read)) and rules: its
/// sandbox, whether it is the claude in front that its hooks named ([`named_front`](crate::data::named_front)), a bill it could not make again ([`bill_again`](crate::fleet::bill_again)), its flags
/// ([`resume_flags`](crate::layout::resume_flags)) and flags a save cannot pass again
/// ([`check_flags`](crate::layout::restore::check_flags)), in `resume restart`'s order, with the
/// pane as that read has it. `Err` with why for any of them, and when the pane cannot be read.
fn resume_changes(pane: &str) -> Result<(Pane, Vec<String>), Refusal> {
    let found =
        crate::data::accounts::read().map_err(|why| Refusal::Unreadable(Refused::accounts_unread(crate::data::Act::Restart, why)))?;
    let read = crate::data::restart_read(pane, &found.accounts)
        .map_err(|why| Refusal::Unreadable(Refused::no_answer(crate::data::Act::Restart, why)))?
        .ok_or_else(|| Refusal::Unreadable(Refused::gone(pane, NO_AGENT)))?;
    if crate::data::agents::mark_apart(&read.pane.claude, &read.pane.pid) {
        return Err(Refusal::Sandbox(crate::fleet::apart(pane, crate::data::agents::APART.into())));
    }
    crate::data::named_front(&read.pane.claude).map_err(|no| Refusal::Unreadable(no.refused(crate::data::Act::Restart, pane)))?;
    if !read.bill.is_empty() {
        crate::fleet::bill_again(&read.bill, &found.accounts).map_err(Refusal::Billed)?;
    }
    let layout = read.layout.as_ref().ok_or_else(|| {
        let why = "tmux's row of it is not one a layout save reads";
        Refusal::Unreadable(Refused::start_unknown(crate::data::Act::Restart, pane, why))
    })?;
    let resumed = crate::layout::resume_flags(layout).map_err(Refusal::Flags)?;
    crate::layout::restore::check_flags(&Ok(resumed.args), &read.pane.id).map_err(Refusal::Flags)?;
    Ok((read.pane, resumed.changes))
}

/// #2671: `R`'s question, in the owner's words: the restart and that any unsent text is lost, then,
/// for a claude [`Pane::busy`] doubts, that a background command may still run ([`BG_LOST`],
/// `m`'s words), and what the resume starts it without that changes its session, `changes`,
/// joined as `resume restart`'s refusal joins them. A yes covers what it names that
/// `resume restart` asks a yes for, in its refusal's order: `dropped` for `changes`, `text` when
/// the draft mark `draft` does not read `0` (with a `0` the draft gate guards the restart, and
/// text typed after the question leaves the pane), and `background` for the doubt.
pub fn ask_before_resume(p: &Pane, draft: Draft, changes: Vec<String>) -> ConfirmAsk {
    let doubt = matches!(p.busy(Asker::Person { yes: Yes::default() }), Verdict::Ask(_));
    let mut lost = crate::kill::UNSENT.to_string();
    if doubt {
        lost.push_str(&format!(" {BG_LOST}"));
    }
    let dropped = !changes.is_empty();
    if dropped {
        lost.push_str(&format!(" It starts without {}.", changes.join(", ")));
    }
    let yes = Yes {
        dropped,
        text: draft != Draft::Empty,
        background: doubt,
        conversation: false,
    }
    .words();
    ConfirmAsk {
        title: (format!("Restart {}?", p.called()), p.wher.clone()),
        text: String::new(),
        lost,
        kill: None,
        yes,
        targets: None,
    }
}

/// A confirm's question, and what a yes to it covers: the words `$COCKPIT_ACTION.yes` carries
/// (#2673), `None` for a question whose yes carries nothing past the action line.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConfirmAsk {
    /// the question and where it is, for the border; both empty for one that `text` asks
    pub title: (String, String),
    /// what stands under the title
    pub text: String,
    /// what a yes loses, which stands under the question in the warning color
    pub lost: String,
    /// `x`'s: the yes is to its [`crate::kill::Ask::seen`]
    pub kill: Option<crate::kill::Ask>,
    pub yes: Option<String>,
    /// #2671: the panes a yes acts on when the read chose them, each with its own yes, as `R` on
    /// a session's ([`session_restart_ask`]); `None` for a row's key, whose pane the confirm holds
    pub targets: Option<Vec<Target>>,
}

/// A Claude session id as the hooks publish it: a UUID, lowercase hex in
/// 8-4-4-4-12. Strict, as it ends up in a command line.
pub fn is_session_id(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 5
        && parts
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(p, n)| p.len() == n && p.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

pub fn extra(key: char) -> Option<&'static Extra> {
    EXTRAS.iter().find(|e| e.key == key)
}

/// A tmux window id as `#{window_id}` prints it: `@` and digits.
pub fn is_window_id(s: &str) -> bool {
    s.strip_prefix('@')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The value `e`'s `.expect` carries for `p`, `None` for an action with none, or the failure note
/// when `e` cannot go ahead, as the value cannot be read.
pub fn expected(e: &Extra, p: &Pane) -> Result<Option<String>, String> {
    e.expect.map(|f| f(p)).transpose()
}

/// What the board exits with: the action line and, when the action names one,
/// the value `$COCKPIT_ACTION.expect` carries.
#[derive(Clone, Debug, PartialEq)]
pub struct Exit {
    pub line: String,
    pub expect: Option<String>,
    /// #2673: what the person said yes to on the action's confirm ([`ConfirmAsk::yes`]), the words
    /// `$COCKPIT_ACTION.yes` carries, `;` between targets ([`exit_for`])
    pub yes: Option<String>,
    /// #3281: the agent the board comes back on after the action, `$COCKPIT_ACTION.next`. [`run`] sets it
    pub next: Option<String>,
}

/// #2671: one pane an action acts on: its id, the value `$COCKPIT_ACTION.expect` carries for it,
/// and the words of the person's yes to it.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub pane: String,
    pub expect: Option<String>,
    pub yes: Option<String>,
}

/// #2671: the board's exit for `verb` on `targets`, its three parts from that one list in its
/// order, so a pane, its value and its yes never fall out of step: the action line names each
/// pane, `.expect` holds each pane's value space apart (`restart` alone names several, whose
/// values hold no space), and `.yes` each pane's words with `;` between panes, none when no pane
/// has a yes. A pane with no value leaves `.expect` out. One target gives the line, value and
/// words as they are. Every caller passes at least one target: an empty list would give an
/// empty `.expect`, which `write_expect` refuses, so the board would write nothing.
pub fn exit_for(verb: &str, targets: &[Target]) -> Exit {
    let panes: Vec<&str> = targets.iter().map(|t| t.pane.as_str()).collect();
    // every pane's value or none, so no value stands beside another pane
    let values: Option<Vec<&str>> = targets.iter().map(|t| t.expect.as_deref()).collect();
    let yes = targets
        .iter()
        .any(|t| t.yes.is_some())
        .then(|| targets.iter().map(|t| t.yes.as_deref().unwrap_or("")).collect::<Vec<_>>().join(";"));
    Exit {
        line: format!("{verb} {}", panes.join(" ")),
        expect: values.map(|v| v.join(" ")),
        yes,
        next: None,
    }
}

/// A confirm that is open: the action it writes on `y` and what it says.
#[derive(Clone, Debug, PartialEq)]
pub struct Confirm {
    /// what `y` acts on, in order: the one agent of a row's key, or the panes of `R` on a
    /// session (#2671), each with its `.expect` value and what a yes to it covers
    /// ([`ConfirmAsk::yes`])
    pub targets: Vec<Target>,
    pub verb: &'static str,
    /// `y`'s verb in the footer
    pub yes: &'static str,
    /// the target in few words, which the row of the yes ends with
    pub target: String,
    /// The row that is lit: 0 is "No, go back", 1 the yes, and 2 the yes to `all`. A new question lights the
    /// no again.
    pub lit: usize,
    /// #3281: the session of `R`'s pane, where it holds another claude `R` can restart: the question then has
    /// a row for the whole session, which asks a question of its own ([`Confirm::session_reading`]). With the
    /// agents that row names ([`idle`]), once they are read
    pub all: Option<(String, String)>,
    /// A filter is on, so a session's question takes only the agents that it keeps, and says so ([`idle`])
    pub filtered: bool,
    /// [`ConfirmAsk::title`]
    pub title: (String, String),
    pub ask: String,
    /// [`ConfirmAsk::lost`]
    pub lost: String,
    /// [`ConfirmAsk::kill`]
    pub kill: Option<crate::kill::Ask>,
    /// #2880: the read its question waits on, while it runs: `y` does nothing then
    pub reading: Option<Reading>,
    /// #2978: what `x` got its yes to ([`crate::kill::Ask::seen`]), while it is read again: the same kills, and
    /// anything else is asked
    pub sure: Option<String>,
}

/// #2880: a confirm's read on a thread of its own ([`read_on_thread`]): its number, which its
/// answer carries, and when the key was pressed.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub seq: u64,
    pub since: Instant,
}

/// The `n` idle agents that `R` restarts in a session. `other`: the one it was pressed on is not among them.
/// `filtered`: there may be more that a filter hides, so it is not all of them.
fn idle(n: usize, other: bool, filtered: bool) -> String {
    if filtered {
        let other = if other { "other " } else { "" };
        return match n {
            1 if other.is_empty() => "the one idle agent you see".into(),
            1 => "the other idle agent you see".into(),
            _ => format!("the {n} {other}idle agents you see"),
        };
    }
    match (n, other) {
        (1, false) => "the one idle agent".into(),
        (1, true) => "the other idle agent".into(),
        (2, false) => "both idle agents".into(),
        (2, true) => "both other idle agents".into(),
        (_, false) => format!("all {n} idle agents"),
        (_, true) => format!("all {n} other idle agents"),
    }
}

/// #2880: what a confirm of `e` says while its question is read.
fn checking(e: &Extra) -> String {
    format!("checking {} ...", e.reads.unwrap_or("it"))
}

/// #2880: how long a confirm's read runs before the board draws [`checking`], so a read that
/// lands sooner shows its question with nothing before it.
pub const SHOWN_AFTER: Duration = Duration::from_millis(150);

impl Confirm {
    /// What the yes does, as the first word of its row.
    fn verb(&self) -> String {
        format!("{}{}", self.yes[..1].to_uppercase(), &self.yes[1..])
    }

    /// `None` for an action that asks nothing, `Err` the note of one the key press refuses. `expect`
    /// is [`expected`]'s value.
    pub fn open(e: &Extra, p: &Pane, expect: Option<String>) -> Result<Option<Self>, String> {
        let Some(ask) = (e.confirm)(p)? else {
            return Ok(None);
        };
        Ok(Some(Self::frame(e, p, expect, ask, None)))
    }

    /// #2880: `e`'s confirm on `p` while read number `seq` reads its question on a thread of its
    /// own ([`read_on_thread`]): it says [`checking`], and [`land`] fills it.
    pub fn reading(e: &Extra, p: &Pane, seq: u64, since: Instant) -> Self {
        let ask = ConfirmAsk {
            text: checking(e),
            ..Default::default()
        };
        Self::frame(e, p, None, ask, Some(Reading { seq, since }))
    }

    /// #2880: whether the board draws the confirm at `now`: once its question is read, or once its
    /// read has run [`SHOWN_AFTER`]. Its keys work from the press on. One whose question is read again stays.
    pub fn shown(&self, now: Instant) -> bool {
        self.sure.is_some()
            || self
                .reading
                .as_ref()
                .is_none_or(|r| now.saturating_duration_since(r.since) >= SHOWN_AFTER)
    }

    fn frame(e: &Extra, p: &Pane, expect: Option<String>, ask: ConfirmAsk, reading: Option<Reading>) -> Self {
        Self {
            targets: vec![Target {
                pane: p.id.clone(),
                expect,
                yes: ask.yes,
            }],
            verb: e.verb,
            yes: e.label,
            target: p.called(),
            lit: 0,
            all: None,
            filtered: false,
            title: ask.title,
            ask: ask.text,
            lost: ask.lost,
            kill: ask.kill,
            reading,
            sure: None,
        }
    }

    /// #2671: `e`'s confirm for every claude of `session` while read number `seq` reads its question and
    /// its panes on a thread of its own ([`Extra::all`]): it says [`checking`] and acts on no pane until
    /// [`land`] fills it.
    pub fn session_reading(e: &Extra, session: &str, seq: u64, since: Instant) -> Self {
        Self {
            targets: vec![],
            verb: e.verb,
            yes: e.label,
            target: session.to_string(),
            lit: 0,
            all: None,
            filtered: false,
            title: Default::default(),
            ask: checking(e),
            lost: String::new(),
            kill: None,
            reading: Some(Reading { seq, since }),
            sure: None,
        }
    }

    /// #2978: the yes to `x`'s question, held while read number `seq` reads it again. The confirm
    /// says so at once, so a slow read shows that the `y` was taken.
    fn again(&mut self, e: &Extra, seq: u64) {
        self.sure = self.kill.as_ref().map(|k| k.seen.clone());
        self.ask = checking(e);
        self.lost.clear();
        self.lit = 0;
        self.reading = Some(Reading {
            seq,
            since: Instant::now(),
        });
    }

    pub fn exit(&self) -> Exit {
        exit_for(self.verb, &self.targets)
    }

    /// The rows to answer: the no, the yes, and the session's.
    fn len(&self) -> usize {
        2 + usize::from(self.all.is_some())
    }

    /// The row that is lit, where a board of `area` shows the rows to answer. `None` where it shows
    /// none: while the question is read, as nobody has read it (#2880), under the floor, and where
    /// the whole question has no room (#2671).
    pub fn rows(&self, area: Rect, g: &Glyphs) -> Option<usize> {
        let body = chrome::room(area).body;
        let there = self.reading.is_none() && !too_small(area) && chrome::choice_fits(g, &self.ask, &self.lost, self.len(), body);
        there.then_some(self.lit)
    }
}

/// An action with no confirm, written as soon as its key is pressed, with [`expected`]'s value.
pub fn at_once(e: &Extra, p: &Pane, expect: Option<String>) -> Exit {
    let t = Target {
        pane: p.id.clone(),
        expect,
        yes: None,
    };
    exit_for(e.verb, &[t])
}

/// #2880: a confirm's question as its read on a thread gives it ([`Extra::confirm`]).
pub type Asked = Result<Option<ConfirmAsk>, String>;

/// #2986: what a confirm's read gives: its question, and the `.expect` value of a row's pane
/// ([`expected`]), read before it, so the yes is for the claude the question is about. A session's
/// question holds each pane's value in its targets, so it gives none here.
pub struct KeyRead {
    pub expect: Option<String>,
    pub ask: Option<ConfirmAsk>,
    /// #3281: the panes that a restart of the row's whole session takes now, for the row that offers it
    pub all: Vec<String>,
}

/// #2986: [`Extra::reads`]'s job for `e` on `p`.
pub fn row_read(e: &Extra, p: &Pane) -> Result<KeyRead, String> {
    let expect = expected(e, p)?;
    let ask = (e.confirm)(p)?;
    Ok(KeyRead { expect, ask, all: vec![] })
}

/// #2880: runs `job`, a confirm's reads, on a thread of its own, in one
/// [`ReadPass`](crate::data::ReadPass), and sends what it gives, with `seq`, on `tx`. A read that
/// never ends holds its thread alone.
pub fn read_on_thread(
    seq: u64,
    job: impl FnOnce() -> Result<KeyRead, String> + Send + 'static,
    tx: Sender<(u64, Result<KeyRead, String>)>,
) {
    std::thread::spawn(move || {
        let _pass = crate::data::ReadPass::begin();
        let _ = tx.send((seq, job()));
    });
}

/// The agents of `session` that the list counts: those under a closed done line too, and with a filter only the ones
/// it keeps.
fn in_session<'p>(ps: &'p [Pane], nav: &'p Nav, session: &'p str) -> impl Iterator<Item = &'p Pane> {
    ps.iter().filter(move |p| self::session(p) == session && find_match(p, &nav.filter))
}

/// #2671: `e`'s confirm for `session`'s agents `ps`, and read number `seq`, which fills it. `opener` is the
/// pane the board was opened from.
fn read_session<'p>(
    e: &'static Extra,
    all: SessionRead,
    session: &str,
    ps: impl Iterator<Item = &'p Pane>,
    seq: u64,
    opener: &str,
    tx: &mpsc::Sender<(u64, Result<KeyRead, String>)>,
) -> Confirm {
    let (s, ps, opener) = (session.to_string(), ps.cloned().collect(), opener.to_string());
    let read = move || {
        all(&s, ps, &opener).map(|ask| KeyRead {
            expect: None,
            ask,
            all: vec![],
        })
    };
    read_on_thread(seq, read, tx.clone());
    Confirm::session_reading(e, session, seq, Instant::now())
}

/// #2880: what the board does with the answer to a confirm's read ([`land`]).
#[derive(Debug, PartialEq)]
pub enum Landed {
    /// no open confirm waits on that read: Esc closed it, or its target went
    Dropped,
    /// the confirm shows its question, and `y` says yes to it
    Asks,
    /// the key asks nothing, as `m` on a pane the account mod moves: its action goes out
    Exit(Exit),
    /// the confirm closed, with this note
    Note(String),
}

/// #2880: fills the confirm `c` with `got`, the answer to read number `seq`, when `c` still
/// waits on that read. An answer that asks nothing sends the action only while `under`, the pane
/// the selected row holds now, is still the confirm's, as rows can move between the press and the
/// answer. `Err` closes it with the refusal as the note.
pub fn land(c: &mut Option<Confirm>, seq: u64, got: Result<KeyRead, String>, under: Option<&str>) -> Landed {
    let Some(o) = c.as_mut().filter(|o| o.reading.as_ref().is_some_and(|r| r.seq == seq)) else {
        return Landed::Dropped;
    };
    let got = got.map(|KeyRead { expect, ask, all }| {
        // the session's row counts what it restarts, and goes where that is this agent alone or nobody
        let own = o.targets.first().map(|t| t.pane.clone()).unwrap_or_default();
        let other = !all.contains(&own);
        o.all = o.all.take().filter(|_| all.iter().any(|id| *id != own));
        if let Some((_, who)) = &mut o.all {
            *who = idle(all.len(), other, o.filtered);
        }
        if expect.is_some() {
            o.targets.iter_mut().for_each(|t| t.expect.clone_from(&expect));
        }
        ask
    });
    let done = match got {
        Ok(Some(ask)) if o.sure.is_some() && o.sure == ask.kill.as_ref().map(|k| k.seen.clone()) => Landed::Exit(o.exit()),
        Ok(Some(ask)) => {
            let new = if o.sure.take().is_some() { crate::kill::CHANGED } else { "" };
            (o.title, o.ask) = (ask.title, format!("{new}{}", ask.text));
            (o.lost, o.kill, o.reading, o.lit) = (ask.lost, ask.kill, None, 0);
            // #2671: a session's read chose its panes; a row's confirm holds its one pane
            match ask.targets {
                Some(targets) => {
                    o.target = format!("{} in {}", idle(targets.len(), false, o.filtered), o.target);
                    o.title.0 = format!("{} {}?", o.verb(), o.target);
                    o.targets = targets;
                }
                None => o.targets.iter_mut().for_each(|t| t.yes.clone_from(&ask.yes)),
            }
            return Landed::Asks;
        }
        Ok(None) if under.is_some() && under == o.targets.first().map(|t| t.pane.as_str()) => Landed::Exit(o.exit()),
        Ok(None) => Landed::Note(format!(
            "cockpit: nothing done, the list moved. Select {}, then try again",
            o.targets.first().map_or(o.target.as_str(), |t| &t.pane)
        )),
        Err(why) => Landed::Note(why),
    };
    *c = None;
    done
}

/// What a key does on the confirm. It owns the keyboard: any other key is
/// `None` and does nothing, a digit included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Yes,
    Back,
    /// light the next row, or the one before
    Move(bool),
    Help,
    Close,
}

/// `rows` is [`Confirm::rows`]: with no rows on screen only the way back and the help are taken. Enter answers
/// what is lit, and "No, go back" is lit until an arrow moves off it (#3238). An Esc and an Enter that come
/// together read as Alt+Enter, so a key with Alt answers nothing.
pub fn confirm_key(k: KeyEvent, rows: Option<usize>) -> Option<Answer> {
    if k.modifiers.contains(KeyModifiers::CONTROL) {
        return matches!(k.code, KeyCode::Char('c')).then_some(Answer::Close);
    }
    if k.modifiers.contains(KeyModifiers::ALT) {
        return None;
    }
    match (k.code, rows) {
        (KeyCode::Char('n') | KeyCode::Esc, _) | (KeyCode::Enter, Some(0)) => Some(Answer::Back),
        (KeyCode::Char('?'), _) => Some(Answer::Help),
        (KeyCode::Char('q'), _) => Some(Answer::Close),
        (KeyCode::Char('y'), Some(_)) | (KeyCode::Enter, Some(_)) => Some(Answer::Yes),
        (KeyCode::Down | KeyCode::Char('j'), Some(_)) => Some(Answer::Move(true)),
        (KeyCode::Up | KeyCode::Char('k'), Some(_)) => Some(Answer::Move(false)),
        _ => None,
    }
}

/// The confirm's footer, those keys only (D19): what the yes does, and the no.
pub fn confirm_hints(g: &Glyphs, yes: &str, no: &str, rows: Option<usize>) -> Vec<(String, String)> {
    let mut ks = vec![];
    if let Some(lit) = rows {
        ks = vec![("Enter", if lit > 0 { yes } else { no }), ("y", yes), (g.key_updown, "move")];
    }
    ks.extend([("?", "keys"), ("esc", no)]);
    chrome::pairs(&ks)
}

/// `?` on the confirm: its keys, and nothing it would ignore. `both`: it has a row for the session too.
pub fn confirm_help_rows(both: bool) -> Vec<(String, String)> {
    [
        ("", "on a question"),
        ("Enter", "take the lit row"),
        ("↑ ↓ j k", "move"),
        ("y", if both { "this agent" } else { "yes, do it" }),
        ("n esc", "back, nothing done"),
        ("?", "this help"),
        ("q ^C", "close this screen, nothing done"),
        ("", ""),
        ("", "every other key does nothing here"),
    ]
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .into()
}

/// D18 on a refresh while the confirm is open: no row moves or goes,
/// so each pane keeps its state, with where it came from (#1725), and its
/// place and takes the rest of its row (the age, the message) from `new`. A
/// target that is gone closes the confirm: `Err` is the note to show.
pub fn held(c: &Confirm, old: &[Pane], new: &[Pane]) -> Result<Vec<Pane>, String> {
    if let Some(t) = c.targets.iter().find(|t| !new.iter().any(|p| p.id == t.pane)) {
        return Err(format!("cockpit: nothing done, {} is closed already", t.pane));
    }
    Ok(old
        .iter()
        .map(|o| match new.iter().find(|n| n.id == o.id) {
            // ended moves a row as a state does (#301), so it is held too
            Some(n) => Pane {
                state: o.state,
                state_from_transcript: o.state_from_transcript,
                wher: o.wher.clone(),
                ended: o.ended,
                ..n.clone()
            },
            None => o.clone(),
        })
        .collect())
}

const DRAW_BUDGET: u8 = 5;

fn transient(e: &std::io::Error) -> bool {
    matches!(e.kind(), std::io::ErrorKind::Interrupted | std::io::ErrorKind::WouldBlock)
}

/// What the worker needs from the key loop to capture what is on screen.
#[derive(Clone, Debug)]
pub struct Want {
    /// the tiles on screen, each with the rows it draws ([`tiles_of`]); none for the list, which captures `pick`
    pub tiles: Vec<(String, usize)>,
    /// the screen the list shows; `None` when it is hidden or a filter keeps no agent
    pub pick: Option<Shot>,
}

/// The captures one fetch makes, `(pane id, rows)`, for the panes `ps` the
/// read gave (`ok`: the read worked). Each is a fork, so only what is on
/// screen: the visible tiles, or the list's selection when its screen
/// shows (#284), one capture at most. A server that did not answer
/// list-panes fails every capture too, and the last ones stay.
pub fn captures(ps: &[Pane], ok: bool, want: &Want) -> Vec<(String, usize)> {
    if want.tiles.is_empty() {
        return split_pick(ps, ok, want).map(|s| vec![(s.id.clone(), s.rows)]).unwrap_or_default();
    }
    let there = |id: &str| ok && ps.iter().any(|p| p.id == id);
    want.tiles.iter().filter(|(id, _)| there(id)).cloned().collect()
}

/// The tiles a board of `area` shows, and the rows of screen each draws.
fn tiles_of(ps: &[Pane], area: Rect, sel: usize, top: usize) -> Vec<(String, usize)> {
    let (_, top, g) = fit(area, ps.len(), sel, top);
    let tile_h = chrome::room(area).rows() / g.rows_shown;
    let rows = tile_h.saturating_sub(if g.full { 4 } else { 3 }).max(1);
    let shown = ps.iter().skip(top * g.cols).take(g.rows_shown * g.cols);
    shown.map(|p| (p.id.clone(), rows)).collect()
}

/// A batch's stdout cut at its marks (#492): the chunk each finished capture
/// printed, byte for byte what that capture alone prints.
#[derive(Debug, PartialEq)]
pub enum Batch<'a> {
    /// every capture ran
    Done(Vec<&'a [u8]>),
    /// tmux stopped at the capture after these: that pane is gone
    Cut(Vec<&'a [u8]>),
    /// more marks than captures, or text after the last: never trust the split
    Lost,
}

/// Cuts `out`, the stdout of [`batch_args`] over `n` captures under `tok`,
/// at its marks: the line `tok-k#` ends capture k. Any other line that starts
/// `tok-` is a mark out of its place, one a pane printed, and nothing after it
/// can be trusted: it is `Lost`, on the `Cut` path too (#548). `ok` is tmux's
/// exit status: tmux stops a command list at the first command that fails,
/// and prints what ran before it.
pub fn split_batch<'a>(out: &'a [u8], tok: &str, n: usize, ok: bool) -> Batch<'a> {
    let head = format!("{tok}-");
    let (mut chunks, mut from, mut at) = (Vec::new(), 0, 0);
    while at < out.len() {
        let end = out[at..].iter().position(|&b| b == b'\n').map_or(out.len(), |k| at + k + 1);
        if out[at..end].starts_with(head.as_bytes()) {
            if out[at..end] != *format!("{head}{}#\n", chunks.len()).as_bytes() {
                return Batch::Lost;
            }
            chunks.push(&out[from..at]);
            from = end;
        }
        at = end;
    }
    match (chunks.len(), ok) {
        _ if from != out.len() => Batch::Lost,
        (k, true) if k == n => Batch::Done(chunks),
        (k, false) if k < n => Batch::Cut(chunks),
        _ => Batch::Lost,
    }
}

/// One tmux command list for every capture: each pane's
/// [`crate::data::preview_args`], then a `display-message` of `tok-k##`, k the
/// capture's place. tmux prints that as `tok-k#`, so the mark never matches
/// the argv a `ps` shows, and a mark seen out of its place shows.
pub fn batch_args(caps: &[(String, usize)], tok: &str) -> Vec<String> {
    let mut a = Vec::new();
    for (k, (id, n)) in caps.iter().enumerate() {
        a.extend(crate::data::preview_args(id, *n));
        a.extend([
            ";".into(),
            "display-message".into(),
            "-p".into(),
            format!("{tok}-{k}##"),
            ";".into(),
        ]);
    }
    a.pop();
    a
}

/// A fresh mark for each call, off std's per-process random hash keys.
pub fn token() -> String {
    use std::hash::{BuildHasher, Hasher};
    let half = || std::collections::hash_map::RandomState::new().build_hasher().finish();
    format!("cockpit-{:016x}{:016x}", half(), half())
}

/// `argv` plus `args` through [`crate::data::tmux_ran`]: its stdout and whether it
/// exited 0, `None` when it did not start or did not end in
/// [`crate::data::TMUX_WAIT`] (#2369), killed then, so the worker is free.
fn run_raw(argv: &[String], args: &[String]) -> Option<(Vec<u8>, bool)> {
    crate::data::tmux_ran(argv, args).ok().map(|(st, out, _)| (out, st.success()))
}

/// One pane's preview on `argv`, as [`crate::data::preview`] takes it on `$COCKPIT_TMUX`:
/// `None` when tmux failed the capture, `Err` when tmux gave no answer
/// ([`crate::data::tmux_ran`]).
fn preview_on(argv: &[String], id: &str, n: usize) -> Result<Option<String>, crate::data::TmuxError> {
    if n == 0 {
        return Ok(Some(String::new()));
    }
    let (st, out, _) = crate::data::tmux_ran(argv, &crate::data::preview_args(id, n))?;
    Ok(st.success().then(|| crate::data::shape_preview(&String::from_utf8_lossy(&out), n)))
}

/// The tiles' previews in one tmux call on `argv` (#492), where [`crate::data::preview`]
/// forks once per tile. A pane gone mid-call stops tmux there: it reads
/// `None`, as its own capture would, and the panes after it go again in one
/// more call. A split that does not add up falls back to a call per pane.
/// A call tmux gives no answer ends the calls: the panes left read `None`
/// (#2369).
/// The result is not in `caps` order: zero-row panes come first, then the
/// rest in `caps` order. The worker reads it into a map by pane id.
pub fn previews(argv: &[String], caps: &[(String, usize)]) -> Vec<(String, Option<String>)> {
    if crate::data::refuses(argv) {
        return caps.iter().map(|(id, _)| (id.clone(), None)).collect();
    }
    let (mut rest, none): (Vec<_>, Vec<_>) = caps.iter().cloned().partition(|c| c.1 > 0);
    let mut got: Vec<_> = none.into_iter().map(|(id, _)| (id, Some(String::new()))).collect();
    while !rest.is_empty() {
        let tok = token();
        let Some((out, ok)) = run_raw(argv, &batch_args(&rest, &tok)) else {
            got.extend(rest.drain(..).map(|(id, _)| (id, None)));
            break;
        };
        let chunks = match split_batch(&out, &tok, rest.len(), ok) {
            Batch::Done(c) | Batch::Cut(c) => c,
            Batch::Lost => {
                // as for the batch, a call tmux gives no answer ends the asking: a tmux
                // that hangs after the batch holds the worker one TMUX_WAIT, not one a tile
                let mut silent = false;
                for (id, n) in rest.drain(..) {
                    let pv = if silent { Ok(None) } else { preview_on(argv, &id, n) };
                    silent |= pv.is_err();
                    got.push((id, pv.ok().flatten()));
                }
                break;
            }
        };
        let left = rest.split_off(chunks.len());
        for (c, (id, n)) in chunks.into_iter().zip(rest) {
            got.push((id, Some(crate::data::shape_preview(&String::from_utf8_lossy(c), n))));
        }
        // a Cut: the first pane left is the one tmux stopped at
        let mut left = left.into_iter();
        got.extend(left.next().map(|(id, _)| (id, None)));
        rest = left.collect();
    }
    got
}

/// What the worker hands the key loop after each job.
pub struct Snapshot {
    pub panes: Vec<Pane>,
    /// what `captures` chose, by pane id
    pub pvs: Vec<(String, Option<String>)>,
    pub took: Duration,
    /// #2876: how long each part of the job took: a fetch that read tmux has its read's parts, a
    /// failed read its time on list-panes (the listing is the one call before it fails), and every
    /// job its previews
    pub parts: Parts,
    /// how the list-panes read failed (#2378), `None` when it worked; `panes` is the last
    /// good one either way
    pub fail: Option<ReadFail>,
    /// #1738: `@cockpit_poll_err` off the last good read, as `panes`: a failed read keeps it, and
    /// the line above the list says that the read failed
    pub poll_err: String,
    /// a fetch read tmux for it; else a capture on the last fetch's panes
    pub fresh: bool,
    /// `@cockpit_subs` that is not a count (#2029), in the reader's words; the subagent files the
    /// subagent thread reads say theirs apart ([`SubsMsg::Read`], #2876)
    pub unread: Option<String>,
}

/// How long the worker waits, with nothing asked, before it fetches again.
pub const TICK: Duration = Duration::from_secs(1);
/// The least time from the end of one fetch to a fetch a push asked for (#492).
/// Hooks fire on every tool call, so ten agents wake the board ten times a
/// second, and a fetch per wake took half a core. Counted from the end, not
/// the start, so a slow fetch still leaves the box this much rest.
pub const PUSH_GAP: Duration = Duration::from_millis(250);

/// What an ask needs from the worker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// The refresh key: a full fetch, now.
    Now,
    /// A push wake, or a key after which tmux may have changed: a full fetch,
    /// at once after a quiet [`PUSH_GAP`], else at its end, so the last wake
    /// of a storm is always fetched.
    Soon,
    /// A new selection, a scroll, the layout key or a new size: only the
    /// captures of what is on screen, now, off the panes the last fetch read.
    /// Held j at 30 Hz was 23 full fetches a second (#492).
    Look,
}

/// What the key loop sends the worker.
pub struct Ask {
    pub kind: Kind,
    pub want: Want,
}

/// What the worker runs next: a fetch reads tmux and then captures, a
/// capture reuses the last fetch's panes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Job {
    Fetch,
    Capture,
}

/// When the worker's next job is due, after the fetch that ended at `done`.
pub struct Pace {
    done: Instant,
    due: Instant,
    look: bool,
}

impl Pace {
    pub fn after(done: Instant) -> Self {
        Pace {
            done,
            due: done + TICK,
            look: false,
        }
    }

    /// When the next fetch is due; a capture asked for is due at once.
    pub fn due(&self) -> Instant {
        self.due
    }

    /// Takes an ask that came at `now`, and returns what it wants captured.
    /// An ask only ever pulls the fetch forward.
    pub fn take(&mut self, ask: Ask, now: Instant) -> Want {
        match ask.kind {
            Kind::Now => self.due = self.due.min(now),
            Kind::Soon => self.due = self.due.min(now.max(self.done + PUSH_GAP)),
            Kind::Look => self.look = true,
        }
        ask.want
    }

    /// The job due at `now`, if any. A due fetch comes first: it captures too.
    /// A capture leaves the fetch where it was.
    pub fn job(&mut self, now: Instant) -> Option<Job> {
        if now >= self.due {
            self.look = false;
            return Some(Job::Fetch);
        }
        std::mem::take(&mut self.look).then_some(Job::Capture)
    }
}

/// The worker's schedule: the job it runs now, and when the next is due.
pub struct Sched {
    pace: Pace,
    job: Job,
}

impl Sched {
    /// A board starts on a fetch.
    pub fn start(now: Instant) -> Self {
        Sched {
            pace: Pace::after(now),
            job: Job::Fetch,
        }
    }

    /// Whether the job now reads tmux; a capture reuses the last fetch's panes.
    pub fn fetches(&self) -> bool {
        self.job == Job::Fetch
    }

    /// The job ended at `end`. A fetch starts the pace over; a capture leaves
    /// it, or held j would push the tick out for good.
    pub fn ran(&mut self, end: Instant) {
        if self.fetches() {
            self.pace = Pace::after(end);
        }
    }
}

/// The key loop has gone: the board is quitting.
#[derive(Debug)]
pub struct Gone;

/// Where the worker's asks come from, and its clock: the key loop's channel
/// and the real clock in the board, a timed list of asks in the tests.
pub trait Inbox {
    fn now(&self) -> Instant;
    /// An ask already waiting, if any.
    fn ready(&mut self) -> Result<Option<Ask>, Gone>;
    /// The first ask by `until`; `None` once `until` has come without one.
    fn until(&mut self, until: Instant) -> Result<Option<Ask>, Gone>;
}

impl Inbox for Receiver<Ask> {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn ready(&mut self) -> Result<Option<Ask>, Gone> {
        match self.try_recv() {
            Ok(a) => Ok(Some(a)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(Gone),
        }
    }

    fn until(&mut self, until: Instant) -> Result<Option<Ask>, Gone> {
        match self.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(a) => Ok(Some(a)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(Gone),
        }
    }
}

/// Blocks until the next job is due, keeping `want` the newest asked for.
/// `false` once the key loop is gone, checked before every job, so nothing
/// runs after the board has quit.
pub fn wait(inbox: &mut impl Inbox, s: &mut Sched, want: &mut Want) -> bool {
    loop {
        loop {
            match inbox.ready() {
                Ok(Some(a)) => *want = s.pace.take(a, inbox.now()),
                Ok(None) => break,
                Err(Gone) => return false,
            }
        }
        if let Some(j) = s.pace.job(inbox.now()) {
            s.job = j;
            return true;
        }
        match inbox.until(s.pace.due()) {
            Ok(Some(a)) => *want = s.pace.take(a, inbox.now()),
            Ok(None) => {}
            Err(Gone) => return false,
        }
    }
}

/// The worker's loop, which the board and the tests both run: `job` runs
/// each job, told whether it fetches and what to capture, and says whether
/// to go on.
pub fn work(inbox: &mut impl Inbox, mut want: Want, mut job: impl FnMut(bool, &Want) -> bool) {
    let mut s = Sched::start(inbox.now());
    loop {
        if !job(s.fetches(), &want) {
            return;
        }
        s.ran(inbox.now());
        if !wait(inbox, &mut s, &mut want) {
            return;
        }
    }
}

/// The snapshots that came since the key loop last looked, as one.
pub struct Drained {
    /// the newest
    pub snap: Snapshot,
    /// the slowest fetch's time among them, and its parts; `None` if all were captures
    pub fetched: Option<(Duration, Parts)>,
}

/// Collapses the waiting snapshots to the newest. `reads` hears of the
/// newest fetch among them, and of no capture: a capture reads no tmux, so a
/// failed fetch and two selections are one failure, not three (D16).
pub fn drain<I>(first: Snapshot, rest: I, reads: &mut Reads, now: Instant) -> Drained
where
    I: Iterator<Item = Snapshot>,
{
    let (mut fetched, mut read) = (None::<(Duration, Parts)>, None);
    let mut note = |s: &Snapshot| {
        if s.fresh {
            if fetched.is_none_or(|(took, _)| s.took >= took) {
                fetched = Some((s.took, s.parts));
            }
            read = Some(s.fail.clone());
        }
    };
    let mut snap = first;
    note(&snap);
    for s in rest {
        note(&s);
        snap = s;
    }
    if let Some(fail) = read {
        reads.got(fail, now);
    }
    Drained { snap, fetched }
}

/// What one turn of the key loop asks for a push wake and a resize event.
#[derive(Debug, PartialEq)]
pub struct Turn {
    pub asks: Vec<Kind>,
    /// a resize event redraws, whatever it asks
    pub redraw: bool,
}

/// A push asks [`Kind::Soon`]. A resize asks [`Kind::Look`] only when the size
/// moved: every push wake raises SIGWINCH too (push.rs), and crossterm hands
/// it over as a resize to the same size. Asking for that one would recapture
/// every tile on every wake, so the push flag asks instead.
pub fn turn(pushed: bool, resize: Option<Rect>, sized: &mut Rect) -> Turn {
    let mut asks = Vec::new();
    if pushed {
        asks.push(Kind::Soon);
    }
    if let Some(here) = resize
        && std::mem::replace(sized, here) != here
    {
        asks.push(Kind::Look);
    }
    Turn {
        asks,
        redraw: resize.is_some(),
    }
}

/// The fetch is fork-heavy, so it runs here and never on the key thread. Asks
/// during a job or a wait collapse; see [`Pace`] for when each runs.
fn worker(mut rx: Receiver<Ask>, tx: Sender<Snapshot>, want: Want) {
    let mut fleet = Fleet::default();
    // the first job is a fetch (Sched::start), so no capture reads this before one sets it
    let mut fail: Option<ReadFail> = None;
    let mut first = true;
    work(&mut rx, want, |fresh, want| {
        let t0 = Instant::now();
        let mut parts = Parts::default();
        if fresh {
            // an Err is a list-panes tmux failed, or a listing it cut at each read; keep the
            // last good tile list rather than blanking the board on one failed read
            // the board waits for no git scan: they start under this, and the next read takes what lands
            // its subagents are the subagent thread's to read ([`sub_reader`], #2876)
            match list_fleet(Duration::ZERO, crate::data::Reads { subs: false, said: true }) {
                Ok(mut got) => {
                    crate::data::github::fill(&mut got.panes, got.github);
                    (parts, fleet, fail) = (got.parts, got, None);
                }
                Err(e) => (parts.list, fail) = (t0.elapsed(), Some(e)),
            }
        }
        let shot = Instant::now();
        // the tiles take each pane's newest rows, all in one tmux call; the
        // list's pane its visible screen, cursor-aware (#284)
        let caps = captures(&fleet.panes, fail.is_none(), want);
        let pvs = if !want.tiles.is_empty() {
            previews(&crate::data::tmux_argv(), &caps)
        } else {
            let (cols, asked) = want.pick.as_ref().map_or((0, &[][..]), |s| (s.cols, &s.asked[..]));
            caps.into_iter()
                .map(|(id, rows)| (id.clone(), crate::data::screen(&id, rows, cols, asked)))
                .collect()
        };
        parts.previews = shot.elapsed();
        let snap = Snapshot {
            panes: fleet.panes.clone(),
            pvs,
            took: t0.elapsed(),
            parts,
            fail: fail.clone(),
            poll_err: fleet.poll_err.clone(),
            fresh,
            unread: crate::data::subagents::take_unread(),
        };
        let sent = tx.send(snap).is_ok();
        // the first rows are what the user waits for, so they do not wait for the loop's next look
        if std::mem::take(&mut first) {
            crate::push::wake_keys();
        }
        crate::data::start_git();
        crate::data::tasks::start();
        crate::data::github::start();
        sent
    });
}

/// #2876: what the subagent thread ([`sub_reader`]) tells the key loop.
enum SubsMsg {
    /// it starts reading this `subagents/` dir
    Start(PathBuf),
    /// the dir's subagents, and the first file of them it could not read, in
    /// [`Snapshot::unread`]'s words
    Read(PathBuf, Vec<Sub>, Option<String>),
}

/// #2876: the board's one reader of subagent files, whose cache
/// ([`subagents::read`](crate::data::subagents::read)) is this thread's. It reads the dirs of the
/// newest order the key loop sent ([`SubsRead::order`]) one at a time, each once a pass, taking a
/// newer order between reads; after a pass it waits for the next order, which each snapshot
/// sends, and reads every dir again, the unchanged files from its cache. A dropped channel either
/// way ends it, the order's before its next read.
fn sub_reader(rx: Receiver<Vec<PathBuf>>, tx: Sender<SubsMsg>) {
    let mut done = HashSet::new();
    while let Ok(mut order) = rx.recv() {
        done.clear();
        loop {
            loop {
                match rx.try_recv() {
                    Ok(newer) => order = newer,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }
            let Some(d) = order.iter().find(|d| !done.contains(*d)).cloned() else {
                break;
            };
            if tx.send(SubsMsg::Start(d.clone())).is_err() {
                return;
            }
            let subs = crate::data::subagents::read(&d, crate::data::sessions::now());
            if tx
                .send(SubsMsg::Read(d.clone(), subs, crate::data::subagents::take_unread()))
                .is_err()
            {
                return;
            }
            done.insert(d);
        }
    }
}

/// #2876: how long one dir's read may take before the key loop leaves it to itself
/// ([`SubsRead::poll`]).
const SUB_HANG: Duration = Duration::from_secs(20);

/// #2876: the key loop's side of the subagent thread ([`sub_reader`]). Keys never wait on it.
struct SubsRead {
    tx: Sender<Vec<PathBuf>>,
    rx: Receiver<SubsMsg>,
    /// each dir's subagents as last read
    got: HashMap<PathBuf, Vec<Sub>>,
    /// the dir the thread reads now, and since when
    reading: Option<(PathBuf, Instant)>,
    /// dirs whose read outlived [`SUB_HANG`]: left out of every order until that read lands, so
    /// only their panes keep their `…`
    hung: HashSet<PathBuf>,
    /// the channels of threads left on a hung read: each sends that read when it returns, then
    /// ends, as its order channel is gone
    left: Vec<Receiver<SubsMsg>>,
}

impl SubsRead {
    fn start() -> Self {
        let (tx, rx) = Self::spawn();
        SubsRead {
            tx,
            rx,
            got: HashMap::new(),
            reading: None,
            hung: HashSet::new(),
            left: vec![],
        }
    }

    fn spawn() -> (Sender<Vec<PathBuf>>, Receiver<SubsMsg>) {
        let (order_tx, order_rx) = mpsc::channel();
        let (msg_tx, msg_rx) = mpsc::channel();
        std::thread::spawn(move || sub_reader(order_rx, msg_tx));
        (order_tx, msg_rx)
    }

    /// Sends the thread the dirs of the unread panes in `ps`, a fetch's, in the order they are
    /// read: `under`'s, the pane the board has selected, then those that need input, then the
    /// rest, less the hung ones. A dir no pane names any more is forgotten, so its work ends.
    fn order(&mut self, ps: &[Pane], under: Option<&str>) {
        let mut unread: Vec<&Pane> = ps.iter().filter(|p| p.subs_unread.is_some()).collect();
        unread.sort_by_key(|p| (Some(p.id.as_str()) != under, !needs(p)));
        let mut named: Vec<PathBuf> = vec![];
        for d in unread.into_iter().filter_map(|p| p.subs_unread.as_ref()) {
            if !named.contains(d) {
                named.push(d.clone());
            }
        }
        self.got.retain(|d, _| named.contains(d));
        self.hung.retain(|d| named.contains(d));
        named.retain(|d| !self.hung.contains(d));
        let _ = self.tx.send(named);
    }

    /// Takes the reads that landed: whether one did, and the first file one could not read. A
    /// read past [`SUB_HANG`] is left to itself on a thread no one waits for, which ends once the
    /// read returns, and a new thread takes the next order; that read, when it lands, is used and
    /// its dir is no longer hung.
    fn poll(&mut self, now: Instant) -> (bool, Option<String>) {
        let (mut landed, mut unread) = (false, None);
        let (got, hung) = (&mut self.got, &mut self.hung);
        self.left.retain(|rx| {
            loop {
                match rx.try_recv() {
                    Ok(SubsMsg::Read(d, subs, u)) => {
                        hung.remove(&d);
                        got.insert(d, subs);
                        landed = true;
                        if unread.is_none() {
                            unread = u;
                        }
                    }
                    Ok(SubsMsg::Start(_)) => {}
                    Err(TryRecvError::Empty) => break true,
                    Err(TryRecvError::Disconnected) => break false,
                }
            }
        });
        while let Ok(m) = self.rx.try_recv() {
            match m {
                SubsMsg::Start(d) => self.reading = Some((d, now)),
                SubsMsg::Read(d, subs, u) => {
                    self.reading = None;
                    self.got.insert(d, subs);
                    landed = true;
                    unread = unread.or(u);
                }
            }
        }
        if let Some((d, _)) = self.reading.take_if(|(_, at)| now.duration_since(*at) > SUB_HANG) {
            log(&format!(
                "board subagents read of {} past {}s, left",
                d.display(),
                SUB_HANG.as_secs()
            ));
            // its last read may be stale by now: the pane is drawn unread until this read lands
            self.got.remove(&d);
            self.hung.insert(d);
            let (tx, rx) = Self::spawn();
            self.tx = tx;
            self.left.push(std::mem::replace(&mut self.rx, rx));
        }
        (landed, unread)
    }

    /// Fills each unread pane in `ps` whose dir has been read, and clears its mark. A pane whose
    /// dir is hung keeps its mark and loses the hook's count, which a read that hangs leaves
    /// unchecked: it is drawn by its own state. Whether a pane changed.
    fn fill(&self, ps: &mut [Pane]) -> bool {
        let mut changed = false;
        for p in ps {
            let Some(d) = p.subs_unread.as_ref() else { continue };
            if let Some(subs) = self.got.get(d) {
                p.subs = subs.clone();
                p.subs_unread = None;
                changed = true;
            } else if self.hung.contains(d) && p.subs_n != 0 {
                p.subs_n = 0;
                changed = true;
            }
        }
        changed
    }
}

/// Each pane's preview, in the order of `ps`. One never fetched draws as an empty body, not as a failed capture.
fn pvs_of(ps: &[Pane], seen: &HashMap<String, Option<String>>) -> Vec<Option<String>> {
    ps.iter().map(|p| seen.get(&p.id).cloned().unwrap_or(Some(String::new()))).collect()
}

/// The pane under the cursor: the list's selection, else the tiles' `sel`.
fn under(list: bool, nav: &Nav, ps: &[Pane], sel: usize) -> Option<String> {
    if list {
        nav.pane(ps).map(|p| p.id.clone())
    } else {
        ps.get(sel).map(|p| p.id.clone())
    }
}

/// The list's pick, when the read worked, still has it, and its screen shows:
/// the one pane the list captures.
fn split_pick<'a>(ps: &[Pane], ok: bool, want: &'a Want) -> Option<&'a Shot> {
    want.pick.as_ref().filter(|s| ok && ps.iter().any(|p| p.id == s.id))
}

/// Whether `cur` is a new pick, or has another size, which the worker must hear of now; it becomes
/// `pick`. The same selection redrawn asks nothing, so a tick captures once.
fn repick(pick: &mut Option<Shot>, cur: Option<Shot>) -> bool {
    if cur == *pick {
        return false;
    }
    *pick = cur;
    true
}

/// The previews a frame draws: none while the pick has no capture yet, which
/// the pane reads as "not read yet" rather than a blank screen.
pub fn shown<'a>(pick: Option<&str>, seen: &HashMap<String, Option<String>>, pvs: &'a [Option<String>]) -> &'a [Option<String>] {
    if pick.is_some_and(|id| !seen.contains_key(id)) { &[] } else { pvs }
}

/// On a new pick, every other agent's screen goes, so going back to one shows
/// `reading` until its capture comes, never an old screen as live. No pick
/// (the tiles) keeps them all.
pub fn forget(seen: &mut HashMap<String, Option<String>>, pick: Option<&str>) {
    if let Some(id) = pick {
        seen.retain(|k, _| k == id);
    }
}

/// The redraw gate's part for the pick: whether a capture has come. A pane no
/// capture has reached and a blank capture both draw `Some("")`, so without it a
/// blank first capture would leave `reading the screen …` up.
pub fn read_gate(pick: Option<&str>, seen: &HashMap<String, Option<String>>) -> &'static str {
    match pick {
        Some(id) if seen.contains_key(id) => "\u{2}read",
        Some(_) => "\u{2}unread",
        None => "",
    }
}

/// tmux's prefix in words and the key that opens a window by its numbers after it. scripts/cockpit-board gives the key,
/// as `cockpit_noted_key` finds it, and none where no key has it.
fn by_number() -> Option<(String, String)> {
    let key = std::env::var("COCKPIT_GO_KEY").ok().filter(|k| !k.is_empty())?;
    Some((prefix_words()?, key_words(&key)))
}

/// tmux's prefix in words, none where it has none.
fn prefix_words() -> Option<String> {
    let prefix = crate::data::tmux(&["display-message", "-p", "#{prefix}"])?;
    let prefix = prefix.trim_end_matches('\n');
    (!prefix.is_empty() && prefix != "None").then(|| key_words(prefix))
}

/// The sentence that says how to close a pane in tmux, with a space before it. Empty where the prefix and x close none.
pub(crate) fn close_there() -> String {
    let keys = || {
        let bound = crate::data::tmux(&["list-keys", "-T", "prefix", "x"])?;
        let (_, at) = bound.trim_end().split_once("-T prefix")?;
        let does = at.trim_start().strip_prefix('x')?.trim_start();
        // confirm-before's -c asks for another key than y
        let asks = does.starts_with("confirm-before ") && does.ends_with(" kill-pane") && !does.contains(" -c ");
        let then = match does {
            "kill-pane" => "",
            _ if asks => ", then y",
            _ => return None,
        };
        Some(format!(" To close it there, press {} x{then}", prefix_words()?))
    };
    keys().unwrap_or_default()
}

/// tmux's name of a key, as `C-b`, in words: `Ctrl+B`.
fn key_words(key: &str) -> String {
    let (mut out, mut rest, mut ctrl) = (String::new(), key, false);
    while let Some((m, word)) = [("C-", "Ctrl+"), ("M-", "Alt+"), ("S-", "Shift+")]
        .into_iter()
        .find(|(m, _)| rest.len() > m.len() && rest.starts_with(m))
    {
        ctrl |= m == "C-";
        out.push_str(word);
        rest = &rest[m.len()..];
    }
    // with Alt alone a capital is another key
    if ctrl && rest.len() == 1 {
        out + &rest.to_uppercase()
    } else {
        out + rest
    }
}

pub fn run(o: &Opts) -> Option<Exit> {
    // #2876: the board's start, until its first rows are drawn
    let mut unpainted = Some(Instant::now());
    // the SIGHUP arm usually wins; this covers a hangup that brings no signal
    let opened = crate::backend::open_input(|| {
        crate::push::cleanup();
        crate::data::agents::kill_lookup();
    });
    if let Err(e) = opened {
        crate::out::err_line(format_args!("cockpit-tui: no usable terminal: {e}"));
        std::process::exit(1);
    }
    // the lookup runs behind the fetch here; dropped at quit, it kills a call still running
    let _agents = crate::data::agents::Background::start();
    let th = Theme::load();
    // the pane that the key was pressed in, from its launcher: with two clients tmux can't tell it from here
    let active = std::env::var("COCKPIT_BOARD_FROM").unwrap_or_default();
    let go = by_number();
    // read before the terminal is taken, so a refusal can still reach stderr
    let t0 = Instant::now();
    let mut note = o.note.as_ref().and_then(|h| {
        let (Handed::Said(f) | Handed::Failed(f)) = h;
        match read_note(f) {
            Ok(n) => n.map(|n| match h {
                Handed::Said(_) => Note::timed(n, NOTE_TTL, t0),
                Handed::Failed(_) => Note::failed(n, t0),
            }),
            Err(e) => {
                crate::out::err_line(format_args!("cockpit-tui: cannot read the note {}: {e}", f.display()));
                None
            }
        }
    });
    let path = state_path();
    let saved = match path.as_deref().map(read_state) {
        Some(Ok(s)) => s.unwrap_or_default(),
        Some(Err(e)) => {
            crate::out::err_line(format_args!("cockpit-tui: board.state ignored: {e}"));
            note.get_or_insert(Note::timed(format!("board.state ignored ({e}); starting fresh"), NOTE_TTL, t0));
            Saved::default()
        }
        None => Saved::default(),
    };
    // the selection to restore once the first good read names its pane
    let mut want = Some(o.select.clone().or(saved.sel));
    // the list is the default layout; `v` swaps to the tiles (D2)
    let (mut list, mut nav) = (true, Nav::new(String::new()));
    // a kept filter comes back kept: the list narrowed, the field closed
    nav.filter = saved.filter.unwrap_or_default();
    nav.done = saved.done;
    nav.live = saved.live;
    nav.popup = popup_rows(std::env::var("COCKPIT_BOARD_ROWS").ok().as_deref());
    let push = Push::start();
    nav.msg.start();
    let mut term = match crate::backend::init(true, true) {
        Ok(t) => t,
        Err(e) => {
            // Push::start() already listed the channel and exit() skips Drop
            crate::push::cleanup();
            crate::out::err_line(format_args!("cockpit-tui: {e}"));
            std::process::exit(1);
        }
    };
    let (mut panes, mut pvs) = (Vec::<Pane>::new(), Vec::<Option<String>>::new());
    // #1738: @cockpit_poll_err at the last good read, which the line above the list shows
    let mut poll_err = String::new();
    // previews survive between snapshots, so a tile scrolled into view shows
    // its last capture instead of a false "capture failed"
    let mut seen: HashMap<String, Option<String>> = HashMap::new();
    let mut looked = Looked::default();
    // when someone last pressed a key or tapped here. They opened the board with one
    let mut pressed = Instant::now();
    let (mut sel, mut top, mut loaded) = (0usize, 0usize, false);
    // a read of the panes worked once: before that nobody can say which conversations run
    let mut read_well = false;
    // the last note that the message box told, which the next one waits behind
    let mut told: Option<String> = None;
    // the highest digit given since the order was set, `None` to have the next read sort ([`arrange`])
    let mut last_num = None;
    let mut help: Option<usize> = None;
    // what is open over the board (#252), while it is open
    let mut overlay: Option<Overlay> = None;
    // D16: when the last good read was, and how many have failed since
    let (mut reads, mut stale_shown) = (Reads::new(Instant::now()), None::<u64>);
    let mut last_hash = 0u64;
    // which signs are dim in this second ([`calls`])
    let mut dim: Vec<bool> = vec![];
    // #291: the read's last outcome, so a tick is logged when it changes
    let mut last_ok = None::<bool>;
    let (mut dirty, mut draw_fails) = (true, 0u8);
    let (mut action_line, mut expect, mut yes) = (None, None::<String>, None);
    let mut confirm: Option<Confirm> = None;
    // an Enter that comes too soon after the screen changed was pressed for the one before, or is still held.
    // `--select`: the board opens again after an action, whose Enter may be down still
    let clock = Instant::now();
    let ms = || clock.elapsed().as_millis() as u64;
    let mut wait = Wait::default();
    let mut taps = Taps::default();
    // whether the open question has an answer that went out, none with no question open, and until when Enter opens no pane
    let (mut answered, mut no_enter) = (None::<bool>, 0);
    wait.frame((false, None), ms(), 0);
    if o.select.is_none() {
        wait.end();
    }
    // #2880: the answers to confirms' reads, the last read's number, whether a read runs, and
    // whether that has been drawn for the open one
    let (read_tx, read_rx) = mpsc::channel::<(u64, Result<KeyRead, String>)>();
    // one read of each kind at a time, by its number: a stuck account folder holds no kill
    let (mut read_seq, mut read_runs, mut checking_drawn) = (0u64, vec![], false);
    // #2978: the row `x` asked about, for its second read
    let mut asked_of: Option<Pane> = None;
    let area = |s: ratatui::layout::Size| Rect::new(0, 0, s.width, s.height);
    // the board's part of the screen, as [`render`] draws it
    macro_rules! here {
        () => {{
            let says = line_says(stale_shown.is_some() && reads.good.is_some(), &poll_err, list.then_some(&nav));
            under_line(area(term.size().unwrap_or_default()), confirm.is_none() && says)
        }};
    }

    let (want_tx, want_rx) = mpsc::channel::<Ask>();
    let (snap_tx, snap_rx) = mpsc::channel::<Snapshot>();
    let first = Want { tiles: vec![], pick: None };
    // the size the captures were last cut to, which a resize event may not move
    let mut sized = area(term.size().unwrap_or_default());
    std::thread::spawn(move || worker(want_rx, snap_tx, first));
    // a failed send means the worker is gone, which the snapshot arm notices
    let ask = |kind: Kind, pick: &Option<Shot>, tiles: &[(String, usize)]| {
        let (pick, tiles) = (pick.clone(), tiles.to_vec());
        let _ = want_tx.send(Ask {
            kind,
            want: Want { tiles, pick },
        });
    };
    // #284: the agent whose screen the list shows, as last asked for
    let mut pick: Option<Shot> = None;
    // the tiles on screen, as last asked for
    let mut tiles: Vec<(String, usize)> = vec![];
    // #1921: where the hook's folders are, and whether one the store refuses went on the footer
    let hook_root = crate::store::state_root(
        std::env::var("XDG_STATE_HOME").ok().as_deref(),
        std::env::var("HOME").ok().as_deref(),
    );
    let mut hooks_told = false;
    // #1954, #1984, #2026, #2029: whether a hook file, subagents/ folder, meta file or transcript a
    // fetch could not read, or a @cockpit_subs that is not a count, went on the footer
    let mut reads_told = false;
    let mut subs = SubsRead::start();

    loop {
        if note.as_ref().is_some_and(|n| n.gone(Instant::now())) {
            note = None;
            dirty = true;
        }
        dirty |= note_guard(&mut note, Instant::now());
        // #2880: a confirm's read ended, so its key reads again, and its answer fills the confirm
        if let Ok((seq, got)) = read_rx.try_recv() {
            read_runs.retain(|(n, _)| *n != seq);
            dirty = true;
            match land(&mut confirm, seq, got, under(list, &nav, &panes, sel).as_deref()) {
                Landed::Exit(x) => {
                    (action_line, expect, yes) = (Some(x.line), x.expect, x.yes);
                    break;
                }
                Landed::Note(msg) => note = Some(Note::failed(named(&msg, &panes, &th.g), Instant::now())),
                Landed::Asks | Landed::Dropped => {}
            }
        }
        // #2876: subagent reads that landed fill their panes
        let (landed, unread) = subs.poll(Instant::now());
        if landed && subs.fill(&mut panes) {
            nav.settle(&panes, here!());
            dirty = true;
        }
        dirty |= note_hooks(&mut note, &mut reads_told, || unread.map(subs_missing), Instant::now());
        if !checking_drawn && confirm.as_ref().is_some_and(|c| c.reading.is_some() && c.shown(Instant::now())) {
            (checking_drawn, dirty) = (true, true);
        }
        nav.clock = crate::data::sessions::now();
        match snap_rx.try_recv() {
            Ok(s) => {
                let t0 = Instant::now();
                let d = drain(s, snap_rx.try_iter(), &mut reads, Instant::now());
                let (mut s, fetched) = (d.snap, d.fetched);
                let ok = s.fail.is_none();
                // #2876: the fetch's unread panes, for the subagent thread's order once the
                // selection is placed; none before the first rows are drawn
                let fetched_panes = (ok && fetched.is_some() && unpainted.is_none()).then(|| s.panes.clone());
                // tmux answers again, so the counts that the border did not get are written now
                dirty |= !ok || chrome::border_missed();
                if s.poll_err != poll_err && !s.poll_err.is_empty() {
                    log(&format!("cockpit-tui: board: the agent view cannot poll: {}", s.poll_err));
                }
                poll_err = s.poll_err;
                // an agent that ends moves the tiles after it, so the selected one can move
                let on = panes.get(sel).map(|p| p.id.clone());
                let was_named = nav.page.and_then(|_| nav.pane(&panes)).map(|p| p.full_label().name(&th.g));
                let was = std::mem::take(&mut panes);
                s.panes.iter_mut().for_each(|p| p.here = p.id == active);
                looked.keep(&mut s.panes);
                let sorts = last_num.is_none();
                // D18: a confirm holds the rows still, and closes if its target went
                match confirm.as_ref().map(|c| held(c, &was, &s.panes)) {
                    None => panes = arrange(&was, s.panes, &mut last_num, nav.clock),
                    Some(_) if !ok => panes = was,
                    Some(Ok(ps)) => panes = arrange(&was, ps, &mut last_num, nav.clock),
                    Some(Err(msg)) => {
                        confirm = None;
                        note = Some(Note::failed(named(&msg, &was, &th.g), Instant::now()));
                        panes = arrange(&was, s.panes, &mut last_num, nav.clock);
                        dirty = true;
                    }
                }
                nav.meet(&panes, sorts && last_num.is_some());
                // #1506: a question closes when it goes or another takes its place
                if ok && let Some(a) = &mut nav.ask {
                    let was = a.clone();
                    let p = panes.iter().find(|p| p.id == a.pane);
                    if let Some(says) = a.over(p.and_then(|p| p.ask.as_ref()), p.is_some()) {
                        nav.ask = None;
                        if !says.is_empty() {
                            note = Some(Note::timed(says, NOTE_TTL, Instant::now()));
                        }
                        dirty = true;
                    } else {
                        dirty |= was != *a;
                    }
                    // an Enter on its way was for what it did until now
                    if was.on && nav.ask.as_ref().map(|a| a.enters()) != Some(was.enters()) {
                        wait.start(ms());
                    }
                }
                seen.retain(|id, _| panes.iter().any(|p| &p.id == id));
                seen.extend(s.pvs);
                pvs = pvs_of(&panes, &seen);
                let here = here!();
                if ok
                    && !panes.is_empty()
                    && let Some(w) = want.take()
                {
                    sel = open_sel(&panes, w.as_deref(), &active);
                    let id = panes[sel].id.clone();
                    // a new board starts on its first row when last time's agent is under the closed line
                    if o.select.as_ref() == Some(&id) {
                        nav.reveal(&panes, id)
                    } else {
                        nav.sel = id
                    }
                }
                if let Some(ps) = &fetched_panes {
                    subs.order(ps, under(list, &nav, &panes, sel).as_deref());
                }
                subs.fill(&mut panes);
                let read = nav.page.map(|_| nav.sel.clone());
                nav.settle(&panes, here);
                // the page of `i` never turns to another agent by itself
                if let Some(id) = read.filter(|id| nav.pane(&panes).is_none_or(|p| p.id != *id)) {
                    let name = was_named.unwrap_or(id);
                    note = Some(Note::timed(format!("{name} is not in the list any more"), NOTE_TTL, Instant::now()));
                    nav.page = None;
                    dirty = true;
                }
                // by identity, as the list (D5). One that is gone leaves its place to the next
                if let Some(id) = on.filter(|id| panes.iter().any(|p| p.id == *id)) {
                    sel = tile_of(&panes, &id);
                }
                (sel, top, _) = fit(here, panes.len(), sel, top);
                let mut extra = gate_extra(&panes, &pvs, nav.clock);
                // #1738: a message that comes or goes with the tiles the same redraws too
                extra.push_str("\u{2}poll");
                extra.push_str(&poll_err);
                if list {
                    extra.push_str(read_gate(pick.as_ref().map(|s| s.id.as_str()), &seen));
                }
                let h = hash_rows(&panes, &extra);
                if h != last_hash || !loaded {
                    last_hash = h;
                    dirty = true;
                }
                loaded = true;
                read_well |= ok;
                // #291: one line a second filled tui.log; log only a slow fetch
                // or a read that started or stopped failing
                // the slowest fetch: a capture in the same drain must not hide it
                if let Some((took, parts)) = fetched
                    && (took > SLOW_TICK || last_ok != Some(ok))
                {
                    log(&format!(
                        "board tick {} tiles fetch {:?} apply {:?} redraw={} ok={} {}",
                        panes.len(),
                        took,
                        t0.elapsed(),
                        dirty,
                        ok,
                        parts.line(took)
                    ));
                }
                last_ok = Some(ok);
                let refused = || hook_root.as_deref().and_then(crate::hook::refused_dir);
                dirty |= note_hooks(&mut note, &mut hooks_told, refused, Instant::now());
                dirty |= note_hooks(&mut note, &mut reads_told, || s.unread.clone().map(subs_missing), Instant::now());
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => break,
        }
        if read_well && list {
            let shown = nav.watched(&panes).filter(|_| nav.live).map(|p| p.id.clone());
            dirty |= nav.msg.tick(&panes, shown.as_deref(), &th);
            let read = shown.filter(|id| matches!(seen.get(id), Some(Some(_))));
            if looked.shows(read.as_deref(), Instant::now(), pressed)
                && let Some(id) = read.filter(|id| panes.iter().any(|p| p.id == *id && p.not_seen()))
            {
                looked.at(&mut panes, &[id]);
                dirty = true;
            }
            if let Some(said) = nav.msg.note() {
                note = Some(Note::failed(said, Instant::now()));
            // one that says what went wrong stays until it is read, and so does the one told before: this one
            // waits for its turn
            } else if !note.as_ref().is_some_and(|n| n.failed || told.as_ref() == Some(&n.text))
                && let Some(text) = nav.msg.told()
            {
                told = Some(text.clone());
                note = Some(Note {
                    text,
                    at: Instant::now(),
                    ttl: None,
                    failed: false,
                });
                dirty = true;
            }
        }
        if loaded {
            dirty |= nav.follow_ask(&panes, list);
        }
        // back on the board after an answer, whichever way its window went
        let now_answered = nav.ask.as_ref().filter(|a| a.on).map(|a| a.sent());
        if std::mem::replace(&mut answered, now_answered) == Some(true) && now_answered.is_none() {
            no_enter = ms() + AFTER_ANSWER_MS;
        }
        // a sign that blinks draws only at a second in which one of them changes
        let now_dim: Vec<bool> = panes.iter().map(|p| calls(p, nav.clock)).collect();
        dirty |= now_dim != dim;
        dim = now_dim;
        // #284: a new selection needs its screen now, not at the next second
        if dirty {
            crate::data::tasks::on(&under(list, &nav, &panes, sel).unwrap_or_default());
            let here = here!();
            if repick(&mut pick, list.then(|| nav.shot(&panes, here, &th)).flatten()) {
                forget(&mut seen, pick.as_ref().map(|s| s.id.as_str()));
                ask(Kind::Look, &pick, &tiles);
            }
            // and so do tiles that came into view
            let now = if list { vec![] } else { tiles_of(&panes, here, sel, top) };
            if now != tiles {
                tiles = now;
                ask(Kind::Look, &pick, &tiles);
            }
        }
        if dirty && !loaded && stale_shown.is_none() {
            // the first fetch can take most of a second, and a popup that is a
            // blank rectangle until it returns reads as a hang
            if taps.draw(&mut term, |f| loading(f, f.area(), &th)).is_ok() {
                dirty = false;
            }
        }
        let now = Instant::now();
        let stale = reads.stale(now);
        if stale != stale_shown {
            stale_shown = stale;
            dirty = true;
        }
        // a first read that hangs must not leave the loading card up forever
        if dirty && (loaded || stale.is_some()) {
            if !list {
                number_done(&mut panes, &mut last_num);
            }
            // the keys and the taps work on what this frame shows
            nav.settle(&panes, here!());
            let v = View {
                panes: &panes,
                pvs: shown(pick.as_ref().map(|s| s.id.as_str()), &seen, &pvs),
                th: &th,
                sel,
                top,
                clock: nav.clock,
                note: note.as_ref(),
                help,
                go: go.as_ref(),
                stale,
                lost: reads.lost(now),
                never: reads.good.is_none(),
                cause: reads.fail.as_ref(),
                list: list.then_some(&nav),
                confirm: confirm.as_ref(),
                poll_err: &poll_err,
            };
            // size() errno can name its tput fallback rather than the terminal,
            // so count failures instead of printing them
            // one of the two: each names the popup's border
            let asks = nav.ask.as_ref().filter(|a| a.on);
            match taps.draw(&mut term, |f| match (&overlay, asks) {
                (Some(o), _) => o.render(f, f.area(), &th),
                (_, Some(a)) if !list || help.is_none() && nav.boxed(&panes, f.area(), &th).is_none() => a.render(f, f.area(), &th),
                _ => render(f, f.area(), &v),
            }) {
                Ok(()) => {
                    let here = area(term.size().unwrap_or_default());
                    let asks = confirm.as_ref().map(|c| (c.ask.clone(), c.rows(here, &th.g).is_some()));
                    wait.frame((help.is_some(), asks), ms(), 0);
                    draw_fails = 0;
                    dirty = false;
                    // #2876: once a run, how long the board took to draw its first rows; the first
                    // draw after a good read decides, and one with no row logs nothing. Only then do the
                    // subagent reads start, so the first fetch and draw have the disk to themselves
                    if reads.good.is_some()
                        && let Some(t) = unpainted.take()
                    {
                        // the double tap that opened the board jumps nowhere
                        wait.guard_taps(ms());
                        if !panes.is_empty() {
                            log(&format!(
                                "board first rows {}ms, {} subagent files opened",
                                t.elapsed().as_millis(),
                                crate::data::subagents::files_opened()
                            ));
                        }
                        subs.order(&panes, under(list, &nav, &panes, sel).as_deref());
                    }
                }
                Err(_) => {
                    draw_fails += 1;
                    if draw_fails >= DRAW_BUDGET {
                        break;
                    }
                }
            }
        }

        // short, because this poll is also how soon a finished fetch is drawn
        let got = match taps.next(Some(Duration::from_millis(50))) {
            Ok(got) => got,
            Err(e) if transient(&e) => Some(Input::Nothing),
            Err(_) => break,
        };
        if got.is_none() && !(wait.over() && wait.takes_tap()) {
            wait.no_input(ms(), crate::backend::wake_unread());
        }
        if !matches!(got, None | Some(Input::Nothing)) {
            pressed = Instant::now();
        }
        // a push only pulls the next fetch forward, so a missed wake costs one
        // second and never a hang; a resize to a new size recaptures now
        let resize = matches!(got, Some(Input::Nothing)).then(|| here!());
        if let Some(here) = resize {
            nav.settle(&panes, here);
        }
        let t = turn(push.pending(), resize, &mut sized);
        let here = here!();
        for k in t.asks {
            ask(k, &pick, &tiles);
        }
        dirty |= t.redraw;
        let mut tapped = taps.tapped();
        let k = match got {
            Some(Input::Key(k)) => k,
            Some(Input::Row(i)) => {
                // a question that is not drawn yet has the keys already
                if !wait.press(ms(), false) || confirm.is_some() {
                    continue;
                }
                dirty = true;
                note = note.filter(|n| n.ttl.is_some());
                // the first tap on the list only leaves the box
                let wrote = nav.busy();
                nav.msg.leave();
                if let Some(says) = nav.leave_ask() {
                    note = Some(Note::timed(says, NOTE_TTL, Instant::now()));
                }
                let lit = if list {
                    nav.tap(i, &panes)
                } else {
                    std::mem::replace(&mut sel, i) == i
                };
                if !lit || wrote {
                    continue;
                }
                if list && nav.field {
                    nav.find_act(FindKey::Keep, &panes);
                }
                tapped = true;
                KeyCode::Enter.into()
            }
            Some(Input::Answer(i)) if confirm.is_none() => {
                let boxed = list && nav.boxed(&panes, here, &th).is_some();
                let Some(a) = nav.ask.as_mut().filter(|a| a.on && wait.press(ms(), false)) else {
                    continue;
                };
                dirty = true;
                match a.tap(&th, i, screen(here), boxed) {
                    Step::Jump => {
                        action_line = Some(format!("jump {}", a.pane));
                        break;
                    }
                    Step::Next => wait.start(ms()),
                    _ => {}
                }
                continue;
            }
            Some(Input::Answer(i)) => {
                let Some(c) = &mut confirm else { continue };
                let Some(lit) = c.rows(here, &th.g) else { continue };
                dirty = true;
                c.lit = i.min(c.len() - 1);
                if lit != c.lit {
                    continue;
                }
                tapped = true;
                KeyCode::Enter.into()
            }
            Some(Input::Mouse(m)) => {
                let down = m.kind == MouseEventKind::ScrollDown;
                let up = m.kind == MouseEventKind::ScrollUp;
                if let Some(a) = nav
                    .ask
                    .as_mut()
                    .filter(|a| a.on && a.scrolls() && (down || up) && confirm.is_none())
                {
                    a.scroll(&th, screen(here), up, WHEEL);
                    dirty = true;
                    continue;
                }
                let covered = confirm.is_some()
                    || help.is_some()
                    || overlay.is_some()
                    || nav.ask.as_ref().is_some_and(|a| a.on)
                    || too_small(here)
                    || panes.is_empty();
                if !(down || m.kind == MouseEventKind::ScrollUp) || covered {
                    continue;
                }
                dirty = true;
                if list && nav.page.is_some() {
                    nav.turn(down, Some(WHEEL), &panes, here, &th);
                } else if list {
                    nav.wheel(down, &panes);
                } else {
                    (sel, top) = wheel(down, sel, panes.len(), &grid(here, panes.len()), top);
                }
                continue;
            }
            Some(Input::Paste(s)) => {
                if nav.msg.writes().is_some() {
                    let p = nav.watched(&panes).cloned();
                    nav.msg.paste(&s, p.as_ref());
                    // an Enter that came along with it sends nothing
                    wait.start(ms());
                    dirty = true;
                } else if let Some(a) = nav.ask.as_mut().filter(|a| a.on) {
                    a.paste(&s);
                    wait.start(ms());
                    dirty = true;
                }
                continue;
            }
            Some(Input::Nothing) | None => continue,
        };
        dirty = true;
        let here = here!();
        if too_small(here) {
            help = None;
        }
        // ^C closes the board from anywhere, the find field included (D22)
        if k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char('c') {
            break;
        }
        if let Some(t) = help {
            // a help screen you have to learn a key to leave is a joke: any
            // key but a scroll key closes it
            let ks = match &confirm {
                Some(c) => confirm_help_rows(c.all.is_some()),
                None => help_rows(&th, list, go.as_ref()).into_iter().map(|(row, _)| row).collect(),
            };
            help = chrome::help_scroll(k.code, t, &ks, screen(here));
            continue;
        }
        if k.code == KeyCode::Enter && !tapped && !wait.takes_enter(ms()) {
            continue;
        }
        // the confirm owns the keyboard: every key it does not name does nothing (D18)
        if let Some(c) = &mut confirm {
            match confirm_key(k, c.rows(here, &th.g)) {
                // a tap on a hint that is not lit yet only lights the yes, as one on its row does
                Some(Answer::Yes) if tapped && k.code != KeyCode::Enter && c.lit != 1 => c.lit = 1,
                // #3281: the session's row asks for all of it
                Some(Answer::Yes) if c.lit == 2 && k.code == KeyCode::Enter => {
                    if let (Some((s, _)), Some(e)) = (c.all.take(), extra('R'))
                        && let Some(all) = e.all
                    {
                        read_seq += 1;
                        checking_drawn = false;
                        read_runs.push((read_seq, e.reads));
                        confirm = Some(Confirm {
                            filtered: nav.filtering(),
                            ..read_session(e, all, &s, in_session(&panes, &nav, &s), read_seq, &active, &read_tx)
                        });
                    }
                }
                Some(Answer::Yes) => {
                    // #2978: a kill ends whatever runs there by now, so its question is read again
                    if let (Some(p), "kill", Some(e)) = (&asked_of, c.verb, extra('x')) {
                        let p = p.clone();
                        read_seq += 1;
                        read_runs.push((read_seq, e.reads));
                        c.again(e, read_seq);
                        // the window its first read gave stays: the yes is for the pane seen then
                        read_on_thread(
                            read_seq,
                            move || {
                                kill_ask(&p).map(|ask| KeyRead {
                                    expect: None,
                                    ask,
                                    all: vec![],
                                })
                            },
                            read_tx.clone(),
                        );
                        continue;
                    }
                    let e = c.exit();
                    (action_line, expect, yes) = (Some(e.line), e.expect, e.yes);
                    break;
                }
                Some(Answer::Move(down)) => {
                    c.lit = if down {
                        (c.lit + 1).min(c.len() - 1)
                    } else {
                        c.lit.saturating_sub(1)
                    }
                }
                Some(Answer::Back) => {
                    // the rows the confirm held may be old: a fetch, paced
                    confirm = None;
                    ask(Kind::Soon, &pick, &tiles);
                }
                Some(Answer::Help) if !too_small(here) => help = Some(0),
                Some(Answer::Close) => break,
                _ => {}
            }
            continue;
        }
        // a question that a person answers has the keys
        if nav.ask.as_ref().is_some_and(|a| a.on) {
            let boxed = if list { nav.boxed(&panes, here, &th) } else { None };
            let Some(a) = &mut nav.ask else { continue };
            match a.key(&th, k, screen(here), boxed) {
                Step::Stay => {}
                Step::Chose => {
                    wait.end();
                    taps.chose();
                }
                Step::Next => wait.start(ms()),
                Step::Close => {
                    if let Some(says) = nav.leave_ask() {
                        note = Some(Note::timed(says, NOTE_TTL, Instant::now()));
                    }
                    // a second Enter opens no pane
                    wait.start(ms());
                }
                Step::Jump => {
                    action_line = Some(format!("jump {}", a.pane));
                    break;
                }
            }
            continue;
        }
        // the box has the keys: every letter is text
        if nav.msg.writes().is_some() {
            let w = nav.box_width(&panes, here);
            let p = nav.watched(&panes).cloned();
            match nav.msg.key(k, p.as_ref(), w) {
                message::Did::Pass if !too_small(here) => help = Some(0),
                message::Did::Asks => wait.start(ms()),
                // an Enter after a letter is meant for the box
                message::Did::Stays if matches!(k.code, KeyCode::Char(_)) => wait.end(),
                _ => {}
            }
            continue;
        }
        // the esc ladder (7.1); under the floor the card's esc closes
        if k.code == KeyCode::Esc && k.modifiers.is_empty() && !too_small(here) {
            let sticky = note.as_ref().is_some_and(|n| n.ttl.is_none());
            match esc_step(
                sticky,
                overlay.is_some(),
                list && nav.page.is_some(),
                list && nav.field,
                list && nav.filtering(),
            ) {
                EscStep::Note => note = None,
                // the overlay's own help takes its esc first
                EscStep::Overlay => {
                    if let Some(o) = &mut overlay
                        && o.key(&th, k.code, screen(here)) == Step::Close
                    {
                        overlay = None;
                    }
                }
                EscStep::Page => nav.page = None,
                EscStep::Field | EscStep::Filter => nav.clear_find(&panes),
                EscStep::Board => break,
            }
            continue;
        }
        if let Some(o) = &mut overlay {
            match o.key(&th, k.code, screen(here)) {
                Step::Stay => {}
                _ => overlay = None,
            }
            continue;
        }
        if !too_small(here)
            && let Some(n) = &note
        {
            let (drop, run) = note_key(n, k.code);
            if drop {
                note = None;
            }
            if !run {
                continue;
            }
        }
        // the field has the keys: every printable key is text, q and x included (D14), also once the window gets too small
        // or the last agent goes in the middle of a word. Only esc is then the card's
        if list && nav.field && !(too_small(here) && k.code == KeyCode::Esc) {
            match find_key(k) {
                Some(FindKey::Close) => break,
                Some(FindKey::Help) => help = Some(0),
                Some(FindKey::Refresh) => {
                    last_num = None;
                    ask(Kind::Now, &pick, &tiles);
                }
                Some(fk) => nav.find_act(fk, &panes),
                None => {}
            }
            continue;
        }
        let Some(a) = action(k, list) else { continue };
        // under the floor or with no tiles nobody can see what a key would do
        if too_small(here) || panes.is_empty() {
            match a {
                Act::Quit => break,
                Act::Help if !too_small(here) => help = Some(0),
                Act::Refresh => ask(Kind::Now, &pick, &tiles),
                _ => {}
            }
            continue;
        }
        let g = grid(here, panes.len());
        // the agent the act keys work on; `None` when a filter keeps none
        let p = if list { nav.pane(&panes) } else { Some(&panes[sel]) };
        let id = p.map(|p| p.id.clone()).unwrap_or_default();
        match (a, p) {
            (Act::Quit, _) => break,
            (Act::Help, _) => help = Some(0),
            // #3281: the next read sorts, as when the board opens. The selection stays on its agent,
            // or goes to the first row when that one is then under the closed done line
            (Act::Refresh, _) => {
                last_num = None;
                ask(Kind::Now, &pick, &tiles);
            }
            (Act::Find, _) => nav.open_find(&panes),
            // on the page of `i` it does nothing, as it could hide the agent of the page
            (Act::Done, _) if nav.page.is_some() => {}
            (Act::Done, _) => nav.toggle_done(&panes),
            (Act::Next, Some(p)) if list && nav.live && nav.page.is_none() && !needs(p) => nav.msg.enter(),
            (Act::Seen | Act::AllSeen, _) => {
                let all = a == Act::AllSeen;
                let ids: Vec<String> = panes
                    .iter()
                    .filter(|p| p.not_seen() && (all || p.id == id))
                    .map(|p| p.id.clone())
                    .collect();
                if ids.is_empty() {
                    note = Some(Note::timed(NONE_UNSEEN.into(), SHORT_NOTE, Instant::now()));
                }
                looked.at(&mut panes, &ids);
            }
            (Act::Live, _) => {
                nav.toggle_live(&panes);
                // no screen from before it was hidden shows as live
                seen.clear();
            }
            // `i` on its page closes it
            (Act::Info, Some(_)) if list => nav.page = nav.page.is_none().then_some(0),
            (Act::PageUp | Act::PageDown, _) if list && nav.page.is_some() => {
                nav.turn(a == Act::PageDown, None, &panes, here, &th);
            }
            (Act::Up | Act::Down, _) if list && nav.page.is_some() => {
                nav.turn(a == Act::Down, Some(1), &panes, here, &th);
            }
            (Act::Layout, _) => {
                // the selection crosses over by identity
                if list {
                    sel = tile_of(&panes, &sel_id(&panes, &nav));
                    (sel, top, _) = fit(here, panes.len(), sel, 0);
                } else {
                    nav.reveal(&panes, id);
                    nav.settle(&panes, here);
                }
                list = !list;
            }
            (Act::Jump | Act::Ask | Act::Review | Act::Panel | Act::Info | Act::Extra(_), None) => {}
            (Act::Extra(c), Some(p)) => {
                let Some(e) = extra(c) else { continue };
                // #3281: another agent of its session that `R` takes, of the rows a filter keeps
                let whole = list && e.all.is_some() && in_session(&panes, &nav, session(p)).any(|o| o.id != p.id && (e.offered)(o));
                if !(e.offered)(p) && !whole {
                    let msg = format!("{} {} {}", p.wher, th.g.dot, e.not_here);
                    note = Some(Note::timed(msg, SHORT_NOTE, Instant::now()));
                    continue;
                }
                if let Some(what) = e.reads {
                    // #2880: one read at a time, so a folder that gives no answer holds one thread
                    if read_runs.iter().any(|(_, r)| *r == e.reads) {
                        let msg = format!("{} {} still reading {what}, {} not sent", p.wher, th.g.dot, e.verb);
                        note = Some(Note::timed(msg, SHORT_NOTE, Instant::now()));
                        continue;
                    }
                    read_seq += 1;
                    checking_drawn = false;
                    read_runs.push((read_seq, e.reads));
                    asked_of = Some(p.clone());
                    // an agent that is busy itself leaves only its session to ask about
                    if let (false, Some(all)) = ((e.offered)(p), e.all) {
                        let s = session(p).to_string();
                        confirm = Some(Confirm {
                            filtered: nav.filtering(),
                            ..read_session(e, all, &s, in_session(&panes, &nav, &s), read_seq, &active, &read_tx)
                        });
                        continue;
                    }
                    confirm = Some(Confirm {
                        all: whole.then(|| (session(p).to_string(), String::new())),
                        filtered: nav.filtering(),
                        ..Confirm::reading(e, p, read_seq, Instant::now())
                    });
                    let (p, opener) = (p.clone(), active.clone());
                    let its: Vec<Pane> = in_session(&panes, &nav, session(&p)).filter(|_| whole).cloned().collect();
                    let read = move || {
                        let mut read = row_read(e, &p)?;
                        // a session with nothing to restart has no row, and the log says why
                        let said = |why: &String| log(&format!("cockpit-tui: board: {} offers no whole session: {why}", e.verb));
                        let all = e
                            .all
                            .filter(|_| whole)
                            .and_then(|all| all(session(&p), its, &opener).inspect_err(said).ok()?);
                        read.all = all.and_then(|a| a.targets).into_iter().flatten().map(|t| t.pane).collect();
                        Ok(read)
                    };
                    read_on_thread(read_seq, read, read_tx.clone());
                    continue;
                }
                let value = match expected(e, p) {
                    Ok(value) => value,
                    Err(msg) => {
                        note = Some(Note::failed(named(&msg, &panes, &th.g), Instant::now()));
                        continue;
                    }
                };
                match Confirm::open(e, p, value.clone()) {
                    Ok(Some(c)) => confirm = Some(c),
                    Ok(None) => {
                        let x = at_once(e, p, value);
                        (action_line, expect, yes) = (Some(x.line), x.expect, x.yes);
                        break;
                    }
                    Err(msg) => note = Some(Note::failed(named(&msg, &panes, &th.g), Instant::now())),
                }
            }
            (Act::Jump, Some(_)) if k.code == KeyCode::Enter && !tapped && ms() < no_enter => {}
            (Act::Jump, Some(_)) => {
                action_line = Some(format!("jump {id}"));
                break;
            }
            (Act::Review, Some(_)) => {
                action_line = Some(format!("review {id}"));
                break;
            }
            // The whole layout, not this agent. The pane named is the one the board comes back to.
            (Act::Layouts, _) => {
                let back = if list { sel_id(&panes, &nav) } else { id };
                action_line = Some(format!("layouts {back}"));
                break;
            }
            (Act::Panel, Some(_)) => {
                action_line = Some(format!("panel {id}"));
                break;
            }
            (Act::Info, Some(_)) => {
                if let Some(line) = info(&id) {
                    action_line = Some(line);
                    break;
                }
                overlay = Some(Overlay::Info(Box::new(crate::info::Screen::open(&id))));
            }
            (Act::Ask | Act::Next, Some(p)) if a == Act::Ask || list && nav.live && nav.page.is_none() => match ask_go(p) {
                AskGo::Popup => {
                    nav.answer(p);
                    // an Enter that is held down since before answers nothing
                    wait.start(ms());
                }
                AskGo::Jump if a == Act::Next => {}
                AskGo::Jump => {
                    action_line = Some(format!("jump {id}"));
                    break;
                }
                AskGo::NotWaiting => {
                    let msg = format!(
                        "{} is not {WAITS_FOR_YOU} {} Enter opens it, /btw asks it while it works",
                        p.wher, th.g.dot
                    );
                    note = Some(Note::timed(msg, SHORT_NOTE, Instant::now()));
                }
            },
            _ if list => nav.act(a, &panes),
            _ => {
                (sel, top) = moved(a, sel, panes.len(), &g, top, &panes);
            }
        }
    }
    nav.msg.leave();
    // nobody reads a note any more, so words of an open question stay in their file, and only those of one that ended move
    if let Some(a) = &mut nav.ask {
        a.on = false;
    }
    nav.leave_ask();
    crate::backend::restore(crate::backend::Screen::Stdout, true);
    // the selection the next board opens on, this trip's or the next prefix w's
    // a quit before a good read placed the selection would save row 0 over the kept one
    let id = (!panes.is_empty()).then(|| {
        if list {
            sel_id(&panes, &nav)
        } else {
            panes[sel.min(panes.len() - 1)].id.clone()
        }
    });
    if let (Some(p), Some(id), false) = (&path, &id, crate::data::readonly() || want.is_some()) {
        let filter = nav.filtering().then(|| nav.filter.clone());
        if let Err(e) = write_state(
            p,
            &Saved {
                sel: Some(id.clone()),
                done: nav.done,
                live: nav.live,
                filter,
            },
        ) {
            crate::out::err_line(format_args!("cockpit-tui: cannot write {}: {e}", p.display()));
        }
    }
    action_line.map(|line| {
        let killed = line.strip_prefix("kill ").and_then(|t| panes.iter().position(|p| p.id == t));
        let next = match killed {
            Some(i) => after_kill(&panes, &nav, list, i),
            None => id,
        };
        Exit { line, expect, yes, next }
    })
}
