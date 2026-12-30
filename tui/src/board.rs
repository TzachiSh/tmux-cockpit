//! The board: a list of agents grouped by tmux session (the default), or one
//! live-preview tile per agent behind `v`. `render` is pure over `&[Pane]` (no
//! tmux, no clock); `run` is the only impure entry.
use crate::ask::popup::{Popup, Step};
use crate::buttons::Wait;
use crate::chrome::{self, Drawn, Hit, Input, Shell, Taps, wrap};
use crate::data::fleet as facts;
use crate::data::subagents::{Sub, SubKind, SubState};
use crate::data::words;
use crate::data::{
    Allowance, Asker, Draft, Fleet, Pane, Parts, ReadFail, State, Verdict, Window, Yes, fmt_dur, hash_rows, list_fleet, log,
};
use crate::push::Push;
use crate::theme::{Glyphs, Theme};
use ansi_to_tui::IntoText;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Padding, Paragraph};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::time::{Duration, Instant};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// The narrowest tile whose two header lines still carry the meaning.
const MIN_TILE_W: u16 = 48;
/// The elapsed rail. A 6-column duration loses its leading digit.
const RAIL_W: usize = 5;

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
    /// tmux's active pane, or the one an open panel in front is for (#3062)
    pub active: &'a str,
    pub note: Option<&'a Note>,
    /// the help's scroll offset while it is open
    pub help: Option<usize>,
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
    /// the grouped list and its selection; `None` draws the tiles (`v`)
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

    /// D16: the card replaces the stale header after 30 s or three failed
    /// reads in a row, and at once when no read has ever worked.
    pub fn lost(&self, now: Instant) -> bool {
        let stale = self.stale(now);
        stale.is_some_and(|s| s >= 30) || self.fails >= 3 || (stale.is_some() && self.good.is_none())
    }
}

/// tmux's active pane, at the tile's top-right end: `▎` is the selection (D14).
/// Open question 1 of the board-panel design; one place to change it.
/// `@` in ascii: every other ascii glyph, `<` (review sent, enter) included, is taken.
const PANE_MARK: (&str, &str) = ("◂", "@");

fn pane_mark(g: &Glyphs) -> &'static str {
    if g.ascii { PANE_MARK.1 } else { PANE_MARK.0 }
}

fn pane_num(id: &str) -> u64 {
    id.trim_start_matches('%').parse().unwrap_or(u64::MAX)
}

/// #3281: the agents sorted: who needs you on top, whatever the session, then each session by name.
/// Inside a group, `(state rank, pane id)`. Only the board's opening, `^L` and going to an agent that
/// newly waits sort; [`arrange`] is for every other read.
pub fn sorted(mut ps: Vec<Pane>) -> Vec<Pane> {
    for p in &mut ps {
        p.raised = urgent(p);
    }
    ps.sort_by_cached_key(|p| {
        let of = if p.raised { "" } else { session(p) };
        (!p.raised, of.to_string(), p.ended, p.state, pane_num(&p.id))
    });
    ps
}

/// #3281: the panes of a read, each in the place and the group it has in `was`, the panes on screen, so
/// no row moves under a finger. One that is new, or went to another session, stands last in its session.
pub fn arrange(was: &[Pane], mut ps: Vec<Pane>) -> Vec<Pane> {
    if was.is_empty() {
        return sorted(ps);
    }
    let mut out: Vec<Pane> = Vec::with_capacity(ps.len());
    for o in was {
        if let Some(i) = ps.iter().position(|p| p.id == o.id && (o.raised || session(p) == session(o))) {
            out.push(Pane {
                raised: o.raised,
                ..ps.remove(i)
            });
        }
    }
    ps.sort_by_key(|p| pane_num(&p.id));
    for p in ps {
        let last = out.iter().rposition(|o| !o.raised && session(o) == session(&p));
        out.insert(last.map_or(out.len(), |k| k + 1), p);
    }
    out
}

/// #3281: the agents that wait for you since the rows were sorted, which the first line names and `u`
/// goes to; under a filter, those it keeps.
fn newly<'p>(ps: &'p [Pane], nav: Option<&Nav>) -> Vec<&'p Pane> {
    let kept = |p: &Pane| nav.is_none_or(|n| find_match(p, &n.filter));
    ps.iter().filter(|p| needs(p) && !p.raised && kept(p)).collect()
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
    let avail = chrome::areas(area, true).rows();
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

/// Under the floor the card hides the board, so only its way out does anything.
pub fn too_small(area: Rect) -> bool {
    chrome::too_small(area, LEAST)
}

pub fn render(f: &mut Frame, area: Rect, v: &View) -> Drawn {
    // #2880: a confirm whose question is still read shows once its read has run SHOWN_AFTER
    let v = &View {
        confirm: v.confirm.filter(|c| c.shown(Instant::now())),
        ..*v
    };
    if let Some(card) = chrome::small(f, area, v.th, LEAST) {
        return card;
    }
    if let Some(top) = v.help {
        let ks = match v.confirm {
            Some(_) => confirm_help_rows(),
            None => help_rows(&v.th.g, v.list.is_some()),
        };
        return chrome::help(f, area, v.th, &ks, top).2;
    }
    if v.panes.is_empty() {
        let drawn = frame(f, area, v, vec![], String::new());
        let at = chrome::areas(area, true);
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
        let mut drawn = frame(f, area, v, confirm_hints(&v.th.g, c, rows), String::new());
        question(f, rows_of(area), chrome::areas(area, true).body, v.th, c, rows, &mut drawn);
        return drawn;
    }
    let drawn = match v.list {
        Some(nav) => list_board(f, area, v, nav),
        None => grid_board(f, area, v),
    };
    if v.lost {
        lost(f, chrome::areas(area, true).body, v);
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
    let shell = Shell {
        title: Some(("", "")),
        hints: if note.is_some() { vec![] } else { hints },
        count: if note.is_some() { String::new() } else { count },
    };
    let mut drawn = shell.draw(f, area, v.th);
    let at = chrome::areas(area, true);
    header(f, at.first, v, &mut drawn);
    if let Some(n) = note {
        let line = note_line(v.th, n, usize::from(at.keys.width));
        if n.failed {
            let wide = DISMISS.len() as u16;
            let on = Rect {
                x: at.keys.x + (line.width() as u16).saturating_sub(wide),
                width: wide,
                ..at.keys
            };
            drawn.add(on.intersection(at.keys), Hit::Key(KeyCode::Esc.into()));
        }
        f.render_widget(line, at.keys);
    }
    drawn
}

/// The body with the margin left of it, where the lit row's mark stands.
fn rows_of(area: Rect) -> Rect {
    let body = chrome::areas(area, true).body;
    Rect {
        x: area.x,
        width: body.right().saturating_sub(area.x),
        ..body
    }
}

fn grid_board(f: &mut Frame, area: Rect, v: &View) -> Drawn {
    let n = v.panes.len();
    let g = grid(area, n);
    // View.top is caller-supplied and the terminal can shrink under it
    let v = &View {
        top: v.top.min(g.rows.saturating_sub(1)),
        ..*v
    };
    let sel = v.sel.min(n - 1);
    let p = &v.panes[sel];
    let count = format!("{} of {n}", sel + 1);
    let mut drawn = frame(f, area, v, keys_on(v, Focus::Agent(needs(p)), Some(p)), count);
    // the tiles have frames of their own, so they take the margin too
    let all = Rect {
        x: area.x,
        width: area.width,
        ..chrome::areas(area, true).body
    };
    tiles(f, all, v, &g, &mut drawn);
    drawn
}

/// The first line's words for an agent that newly waits (#3281).
const NEW: &str = "New: ";
const GOES: &str = "u goes there";

/// The first row: "Board" where no border says it, then the counts.
/// Parts that do not fit drop whole, never cut mid-word: the agent count
/// first, then the filter that is kept, then the error and needs counts, then why the
/// agent view cannot poll (#1738), its message cut to fit beside the
/// stale age. The stale age goes last, as it is the one that says the rest
/// may be wrong, and only it says that a read failed.
fn header(f: &mut Frame, area: Rect, v: &View, drawn: &mut Drawn) {
    let th = v.th;
    let n = v.panes.len();
    let needs = v.panes.iter().filter(|p| self::needs(p)).count();
    let errors = v.panes.iter().filter(|p| p.state == State::Error && !p.ended).count();
    let plural = |k: usize| if k == 1 { "" } else { "s" };
    let name = if chrome::named() { "" } else { "Board  " };
    let w = usize::from(area.width).saturating_sub(name.width());
    // (drop rank, what stands before it, text, colour): the lowest rank goes first
    let sep = ", ";
    let mut parts = vec![];
    if n > 0 {
        parts.push((1, sep, format!("{n} agent{}", plural(n)), th.meta));
    }
    if needs > 0 {
        parts.push((4, sep, format!("{needs} needs you"), th.needs));
    }
    if errors > 0 {
        parts.push((3, sep, format!("{errors} error{}", plural(errors)), th.error));
    }
    // the find field takes the letter as text, and a question knows no `u`
    let goes = v.confirm.is_none() && !v.lost && !v.list.is_some_and(|n| n.field);
    // #3281: its row stays where it is, so the first line says who it is. A tap on it is `u`
    if let [p, more @ ..] = newly(v.panes, v.list).as_slice() {
        let more = if more.is_empty() {
            String::new()
        } else {
            format!(" +{}", more.len())
        };
        parts.push((5, "  ", format!("{NEW}{}{more}", th.g.trunc(&p.called(), 16)), th.needs));
        if goes {
            parts.push((0, "  ", GOES.into(), th.meta));
        }
    }
    if let Some(nav) = v.list.filter(|n| n.filtering() && !n.field) {
        parts.push((2, sep, format!("Find: {}", th.g.trunc(nav.filter.trim(), 24)), th.value));
    }
    let stale = v.stale.filter(|_| !v.never).map(|s| format!("stale {}", fmt_dur(s)));
    let stale_w = stale.as_ref().map_or(0, |s| s.width() + sep.width());
    if let Some(s) = stale {
        parts.push((7, sep, s, th.error));
    }
    if !v.poll_err.is_empty() {
        let head = format!("{} agent view cannot poll: ", th.g.error);
        let room = w.saturating_sub(head.width() + stale_w);
        parts.push((6, sep, format!("{head}{}", th.g.trunc(v.poll_err, room)), th.error));
    }
    let wide = |ps: &[(u8, &str, String, Color)]| ps.iter().map(|p| p.1.width() + p.2.width()).sum::<usize>();
    while wide(&parts) > w + parts.first().map_or(0, |p| p.1.width()) {
        let Some(k) = (0..parts.len()).min_by_key(|&k| parts[k].0) else {
            break;
        };
        parts.remove(k);
    }
    let mut spans = vec![Span::styled(name, Style::new().fg(th.value).add_modifier(Modifier::BOLD))];
    let mut x = area.x + name.width() as u16;
    for (i, (_, sep, t, c)) in parts.into_iter().enumerate() {
        let sep = if i > 0 { sep } else { "" };
        x += sep.width() as u16;
        let on = Rect {
            x,
            width: t.width() as u16,
            ..area
        };
        x = on.right();
        if goes && (t.starts_with(NEW) || t == GOES) {
            drawn.add(on.intersection(area), Hit::Key(KeyCode::Char('u').into()));
        }
        spans.push(Span::styled(sep, Style::new().fg(th.meta)));
        spans.push(Span::styled(t, Style::new().fg(c)));
    }
    f.render_widget(Line::from(spans), area);
}

/// The hints for what has the keys. `p` is the selected agent, which decides the extras offered (#301).
fn keys_on(v: &View, focus: Focus, p: Option<&Pane>) -> Vec<(String, String)> {
    let live = Pane::default();
    let mut ks = hints_on(&v.th.g, v.list.is_some(), focus, p.unwrap_or(&live));
    // #313: `s` where the agent's tree gets a line, its verb the tree's state, after `a`
    if let (Some(nav), Focus::Agent(_), Some(p)) = (v.list, focus, p)
        && nav.shows(v.panes, &p.id)
    {
        let verb = if nav.trees.contains(&p.id) { "hide" } else { "tree" };
        let at = ks.iter().position(|(k, _)| k == "a").map_or(0, |k| k + 1);
        ks.insert(at, ("s".into(), verb.into()));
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

/// A failure note ends with its way out, [`DISMISS`], which the cut never
/// takes (D20). It starts with the glyph tier's cross.
fn note_line(th: &Theme, n: &Note, w: usize) -> Line<'static> {
    let g = &th.g;
    if !n.failed {
        return Line::from(Span::styled(g.trunc(&n.text, w), Style::new().fg(th.value)));
    }
    let tail = format!(" {} ", g.dot);
    let text = g.trunc(&format!("{} {}", g.error, n.text), w.saturating_sub(tail.width() + DISMISS.width()));
    Line::from(vec![
        Span::styled(text, Style::new().fg(th.error)),
        Span::styled(tail, Style::new().fg(th.value)),
        Span::styled(&DISMISS[..3], Style::new().fg(th.accent)),
        Span::styled(&DISMISS[3..], Style::new().fg(th.value)),
    ])
}

/// What has the keys: an agent (`true` on a `▲`), or a list header (`true`
/// when folded). The tiles only ever have an agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Agent(bool),
    Head(bool),
}

/// The footer's hints from the key table, in priority order, for what has the
/// keys (D19): `a` answers a ▲ and asks anything else (D14), and a header
/// lists the fold keys instead. Only keys the dispatch takes there.
pub fn hints(g: &Glyphs, list: bool, focus: Focus) -> Vec<(String, String)> {
    hints_on(g, list, focus, &Pane::default())
}

/// [`hints`] on the agent `p`: only the extras it is offered (#301). `hints`
/// is this on a live agent, which `o` is not offered on.
pub fn hints_on(g: &Glyphs, list: bool, focus: Focus, p: &Pane) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = KEYS
        .iter()
        .filter(|k| k.on.shown(list))
        .filter_map(|k| {
            let verb = match focus {
                Focus::Agent(_) => k.hint,
                Focus::Head(_) => k.head,
            };
            if verb.is_empty() {
                return None;
            }
            let verb = match (k.acts, focus) {
                ([Act::Ask], Focus::Agent(true)) => "answer",
                ([Act::Toggle], Focus::Head(true)) => "unfold",
                _ => verb,
            };
            // `n p` is one hint for two keys, as the mockups draw it
            let key = if k.acts == [Act::NextSess, Act::PrevSess] {
                k.keys
            } else {
                k.keys.split_whitespace().next().unwrap_or(k.keys)
            };
            // the key line's own names: Enter, and esc for what closes (#3238)
            let key = match key {
                "↵" => "Enter".to_string(),
                "q" => "esc".to_string(),
                k => names(g, k),
            };
            Some((key, verb.to_string()))
        })
        .collect();
    // #228's actions need an agent, or a header where they act on one (#2671); they go last
    // before `?`, so the cut takes them first
    let at = out.iter().position(|(k, _)| k == "?").unwrap_or(out.len());
    let on = EXTRAS.iter().filter(|e| match focus {
        Focus::Agent(_) => (e.offered)(p),
        Focus::Head(_) => e.head.is_some(),
    });
    out.splice(at..at, on.map(|e| (e.key.to_string(), e.label.to_string())));
    out
}

/// The key table speaks unicode; the ascii tier names the keys instead.
pub(crate) fn names(g: &Glyphs, s: &str) -> String {
    if !g.ascii {
        return s.to_string();
    }
    s.replace("⇧⇥", &format!("S-{}", g.key_tab))
        .replace('⇥', g.key_tab)
        .replace('↵', g.key_enter)
        .replace('←', g.key_left)
        .replace('→', g.key_right)
        .replace("↑ ↓", g.key_updown)
}

/// The redraw gate's extra input: `hash_rows` skips the ages, so hash the rail's
/// rendered text, which changes only when the printed age does. The allowance's
/// countdown goes in the same way, as printed (#1600). Each part of it also says
/// whether it warns, which changes its colour and not its text (#1709). Each preview,
/// then each pane's age and allowance, is one entry opened by `\u{2}`, in pane order,
/// so text that moves to another pane changes the gate's (#1855).
pub fn gate_extra(ps: &[Pane], pvs: &[Option<String>]) -> String {
    let previews = pvs.iter().map(|p| p.as_deref().unwrap_or("\u{1}").to_string());
    let panes = ps.iter().map(|p| {
        let mut e = p.since.map(fmt_dur).unwrap_or_default();
        e.extend(p.allow.iter().flat_map(allow_parts).map(|(s, warn)| format!("{s}{warn}")));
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
            // the printed number is absolute, the one Act::Tile resolves
            let k = (v.top + r) * g.cols + c;
            let Some(p) = v.panes.get(k) else { continue };
            if !v.lost {
                drawn.add(*cell, Hit::Row(k));
            }
            // a short pvs is "not fetched yet" and draws nothing; a stored
            // None is a failed capture and says so
            let pv = v.pvs.get(k).map(|o| o.as_deref());
            tile(f, *cell, p, k + 1, pv, k == v.sel, p.id == v.active, g.full, v.th);
        }
    }
}

fn dimmed(p: &Pane) -> bool {
    p.ended || drawn(p) >= State::Done
}

/// #454: the state the row draws. A lead whose turn is done while a teammate or
/// subagent still runs draws running, as its work goes on; display only, so
/// @panestate, the row's doing and its age stay the lead's. Whether one runs is
/// [`Pane::subs_running`], the count the badge shows (#1999).
fn drawn(p: &Pane) -> State {
    if p.state == State::Done && p.subs_running() > 0 {
        State::Running
    } else {
        p.state
    }
}

/// #301: an ended agent waits on nobody, whatever @panestate it was left with.
fn needs(p: &Pane) -> bool {
    p.state == State::NeedsInput && !p.ended
}

/// The row's state glyph: an ended agent has its own, never the `▲` it died on.
fn glyph(th: &Theme, p: &Pane) -> (&'static str, ratatui::style::Color) {
    if p.ended { (th.g.ended, th.meta) } else { th.glyph(drawn(p)) }
}

/// What the agent does, for its row and its tile (#3281), as a kind and its text: the question it waits
/// with, what failed, the last thing it said once it is done, else its newest tool call.
fn does(p: &Pane) -> String {
    match p.state {
        State::NeedsInput if !p.msg.is_empty() => words::line("Ask", &p.msg),
        State::Error if !p.msg.is_empty() => words::line("Failed", &p.msg),
        State::Error => words::line("Failed", &p.does()),
        State::Done if !p.said.is_empty() => words::line("Said", &p.said),
        _ => p.does(),
    }
}

/// The word an ended agent shows where the doing line goes.
const ENDED: &str = "ended";

#[allow(clippy::too_many_arguments)]
fn tile(f: &mut Frame, cell: Rect, p: &Pane, num: usize, pv: Option<Option<&str>>, focused: bool, active: bool, full: bool, th: &Theme) {
    // ratatui caches layouts, so the grid is re-split every frame; a tile too
    // small for a border and one content row is skipped rather than drawn torn.
    if cell.width < 8 || cell.height < 3 {
        return;
    }
    let g = &th.g;
    let needs = needs(p);
    let (gl, gl_c) = glyph(th, p);
    let (rv, rv_c) = th.review_mark(&p.review);

    let border_c = if needs {
        th.needs
    } else if p.state == State::Error && !p.ended {
        th.error
    } else if focused {
        th.accent
    } else {
        th.meta
    };

    // the pane mark takes the title's right end, so the left one budgets for it
    let inner_w = (cell.width.saturating_sub(2) as usize).saturating_sub(if active { 3 } else { 0 });
    let n = num.to_string();
    let panel = panel_mark(p, th);
    let panel_w = panel.as_ref().map_or(0, |m| m.content.width() + 1);
    let fixed = 1 + n.width() + 1 + gl.width() + rv.width() + 1 + panel_w;
    let wher = g.trunc_middle(&p.wher, inner_w.saturating_sub(fixed + 1));
    let sep = format!(" {} ", g.dot);
    let title_w = inner_w.saturating_sub(fixed + wher.width() + sep.width() + 1);

    let title_c = if dimmed(p) { th.meta } else { th.value };
    // the selection is ▎ plus reverse, so it survives NO_COLOR (D17)
    let num_st = if focused {
        Style::new().fg(th.accent).add_modifier(Modifier::REVERSED)
    } else {
        Style::new().fg(th.meta)
    };
    let mut top = vec![
        Span::styled(if focused { g.active } else { " " }, Style::new().fg(th.accent)),
        Span::styled(n, num_st),
        Span::raw(" "),
        Span::styled(
            gl,
            Style::new()
                .fg(gl_c)
                .add_modifier(if needs { Modifier::BOLD } else { Modifier::empty() }),
        ),
        Span::styled(rv, Style::new().fg(rv_c)),
        Span::raw(" "),
    ];
    top.extend(panel.into_iter().flat_map(|m| [m, Span::raw(" ")]));
    top.push(Span::styled(wher, Style::new().fg(th.meta)));
    if title_w > 0 {
        top.push(Span::styled(sep, Style::new().fg(th.faint)));
        top.push(Span::styled(shown_label(p, g, title_w).0, Style::new().fg(title_c)));
        top.push(Span::raw(" "));
    }

    // no key hints on the frame: the footer is the board's one key bar (D19)
    let mut block = Block::bordered()
        .border_set(if focused { g.thick } else { g.plain })
        .border_style(Style::new().fg(border_c))
        .title(Line::from(top));
    if active {
        block = block.title(Line::from(Span::styled(format!(" {} ", pane_mark(g)), Style::new().fg(th.accent))).right_aligned());
    }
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
    f.render_widget(Paragraph::new(head_lines(p, inner.width as usize, hdr as usize, needs, th)), hd);

    // the right pane's screen rules (#354, #284): the newest rows, the last on
    // the bottom row, and a line cut at the edge marked. A failed capture says
    // so, never a blank body, or a gone pane and a quiet one look the same.
    if pv.is_none() {
        return;
    }
    let (screen, _) = screen_lines(pv, body.height as usize, body.width as usize, th);
    let mut para = Paragraph::new(screen);
    if dimmed(p) {
        // expressed twice: a terminal that ignores DIM still gets the meta title
        para = para.style(Style::new().add_modifier(Modifier::DIM));
    }
    f.render_widget(para, body);
}

/// The card's bottom border: the account and its allowance, then the model and the context,
/// else the account and its allowance alone, else the context alone, each whole in `w` or not
/// at all (#1330 A2, #1600, #1601). A window at its warning line is drawn in the warning
/// colour, and the rest in the meta one (#1602). #2673: a tile that shows the spent notice
/// ([`spent_shown`]) tries the account and the notice without the allowance, then the notice
/// alone, before the context alone.
fn tile_foot(p: &Pane, th: &Theme, w: usize) -> Option<Line<'static>> {
    let g = &th.g;
    let sep = format!(" {} ", g.dot);
    let acct = acct_parts(p, g);
    let ctx = ctx_text(p, g).map(|c| vec![(c, false)]);
    let both = acct.clone().zip(ctx.clone()).map(|(a, c)| [a, c].concat());
    let spent = spent_shown(p).then(|| vec![(spent_tile(g), true)]);
    let named = spent
        .clone()
        .map(|s| p.account.iter().map(|n| (n.clone(), false)).chain(s).collect::<Vec<_>>());
    let fits =
        |ps: &Vec<(String, bool)>| ps.iter().map(|(s, _)| s.width()).sum::<usize>() + sep.width() * ps.len().saturating_sub(1) + 2 <= w;
    let parts = [both, acct, named, spent, ctx].into_iter().flatten().find(fits)?;
    let meta = Style::new().fg(th.meta);
    let mut spans = vec![Span::styled(" ", meta)];
    for (i, (s, warn)) in parts.into_iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled(sep.clone(), meta));
        }
        spans.push(Span::styled(s, if warn { Style::new().fg(th.error) } else { meta }));
    }
    spans.push(Span::styled(" ", meta));
    Some(Line::from(spans))
}

/// #1601: the pane's account name, then the spent notice while auto mode leaves the pane there
/// (#2673, [`spent_tile`], [`spent_shown`]), then its allowance (#1600), each part with whether
/// it is at its warning line (#1602), the notice drawn as one; `None` with neither.
fn acct_parts(p: &Pane, g: &Glyphs) -> Option<Vec<(String, bool)>> {
    let name = p.account.iter().map(|n| (n.clone(), false));
    let spent = spent_shown(p).then(|| (spent_tile(g), true));
    let parts: Vec<(String, bool)> = name.chain(spent).chain(p.allow.iter().flat_map(allow_parts)).collect();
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

/// #1600: `5h 58% 2h10m` and `7d 82% 3d`, what is left of each open window and the time to
/// its reset, the weekly one with `ahead` when it runs ahead of its pace (#1602), and
/// `12m ago` last once the reading is [`AGED`] old. Each part says whether it is at its
/// warning line (#1602).
pub(crate) fn allow_parts(a: &Allowance) -> Vec<(String, bool)> {
    let win =
        |label: &str, w: Option<Window>, mark: &str| w.map(|w| (format!("{label} {}% {}{mark}", 100 - w.used, fmt_dur(w.left)), w.warn));
    let mark = if a.ahead { " ahead" } else { "" };
    let mut parts: Vec<(String, bool)> = [win("5h", a.five, ""), win("7d", a.week, mark)].into_iter().flatten().collect();
    if a.age >= AGED {
        parts.push((format!("{} ago", fmt_dur(a.age)), false));
    }
    parts
}

fn head_lines(p: &Pane, iw: usize, rows: usize, needs: bool, th: &Theme) -> Vec<Line<'static>> {
    let g = &th.g;
    // one column of air before the rail, or a title that fills its budget
    // runs straight into the elapsed time
    let text_w = iw.saturating_sub(RAIL_W + 1);
    let age = p.since.map(fmt_dur).unwrap_or_default();
    // claudectl's escalation: "blocked 4m12s" in meta reads as a fact, in red as a queue
    let rail_c = match (needs, p.since) {
        (true, Some(s)) if s >= 300 => th.needs,
        (true, Some(s)) if s >= 60 => th.error,
        _ => th.meta,
    };
    // {:>w} is a minimum, not a maximum: a duration past 9999d would take six
    // columns and render an age with its unit clipped off
    let rail = Span::styled(format!(" {:>RAIL_W$}", g.trunc(&age, RAIL_W)), Style::new().fg(rail_c));

    let mut out = Vec::new();
    if needs {
        let parts = fold(&does(p), text_w, iw, rows, g);
        out.push(Line::from(vec![
            Span::styled(pad(parts[0].clone(), text_w), Style::new().fg(th.needs)),
            rail,
        ]));
        for extra in &parts[1..] {
            out.push(Line::from(Span::styled(extra.clone(), Style::new().fg(th.needs))));
        }
    } else {
        // never the word "unknown": a pane with no transcript reads as a dash
        let doing = if p.ended {
            g.trunc(ENDED, text_w)
        } else if p.other {
            g.trunc(NO_STATE, text_w)
        } else if does(p).is_empty() {
            g.trunc(g.dash, text_w)
        } else {
            g.trunc(&does(p), text_w)
        };
        out.push(Line::from(vec![
            Span::styled(pad(doing, text_w), Style::new().fg(if dimmed(p) { th.meta } else { th.value })),
            rail,
        ]));
        if rows > 1 && !p.said.is_empty() && p.state != State::Done {
            out.push(Line::from(Span::styled(g.trunc(&p.said, iw), Style::new().fg(th.quote))));
        }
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
    let age = fmt_dur(v.stale.unwrap_or(0));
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
    let name = if chrome::named() { "" } else { "Board" };
    let shell = Shell {
        title: Some((name, "")),
        hints: vec![],
        count: String::new(),
    };
    let drawn = shell.draw(f, area, th);
    let say = format!("Reading the agents{}", th.g.ellipsis);
    let body = chrome::areas(area, true).body;
    f.render_widget(Line::styled(say, Style::new().fg(th.meta)), body);
    drawn
}

/// The `?` rows for the layout on screen (D2): the key table by group, then
/// what each glyph means.
pub fn help_rows(g: &Glyphs, list: bool) -> Vec<(String, String)> {
    let head = |t: &str| (String::new(), t.to_string());
    let mut out = vec![];
    let grps: &[(Grp, &str)] = if list {
        &[
            (Grp::Move, "move"),
            (Grp::Fold, "groups"),
            (Grp::Act, "act on the selected agent"),
            (Grp::View, "view"),
        ]
    } else {
        &[(Grp::Move, "move"), (Grp::Act, "act on the selected agent"), (Grp::View, "view")]
    };
    for &(grp, title) in grps {
        if !out.is_empty() {
            out.push((String::new(), String::new()));
        }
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
                ("↵", "keep the filter, close the field"),
                ("esc", "clear the filter, close the field"),
                ("F1", "this help"),
                ("^C", "close the board"),
            ]
            .map(|(k, v)| (names(g, k).replace('⌫', g.key_bksp), v.to_string())),
        );
    }
    out.push((String::new(), String::new()));
    out.push(head(if list { "on a row" } else { "on a tile" }));
    let mut legend = vec![
        (g.needs, "needs you"),
        (g.error, "error"),
        (g.running, "running"),
        (g.done, "done"),
        (g.idle, "idle"),
        (g.ended, "ended, or a subagent with no recorded end (may still run)"),
        (g.review_pending, "review pending"),
        (g.review_sent, "review sent"),
        (g.panel, "an open panel, with what its call does"),
    ];
    if list {
        legend.extend([
            (fold_mark(g, false), "an open group"),
            (fold_mark(g, true), "a folded group"),
            (g.sub, "subagents running, failed; s opens the tree"),
            (if g.ascii { SUB_STOP.1 } else { SUB_STOP.0 }, "stopped by you"),
            (if g.ascii { SUB_IDLE.1 } else { SUB_IDLE.0 }, "an idle teammate (between turns)"),
        ]);
    }
    legend.extend([(g.active, "the selection"), (pane_mark(g), "tmux's active pane")]);
    out.extend(legend.into_iter().map(|(k, v)| (k.to_string(), v.to_string())));
    out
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
    Fold,
    Unfold,
    Toggle,
    FoldAll,
    UnfoldAll,
    NextSess,
    PrevSess,
    Layout,
    /// `L`: the layout saves, `cockpit-board` running `tm -r` (#1691 task 5)
    Layouts,
    /// `/`: open the find field (D7)
    Find,
    /// one of [`EXTRAS`], by its key
    Extra(char),
    /// `s`: open or close the selected agent's subagent tree, or a session's (#313)
    Tree,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Grp {
    Move,
    Fold,
    Act,
    View,
}

/// Which layout a key row belongs to: `h`, `l` and the digits mean different
/// things in the list and the tiles (D2, 9.1).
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
    /// the footer's verb on an agent; empty keeps the key out of that footer
    pub hint: &'static str,
    /// the footer's verb on a list header (D19); empty keeps it out
    pub head: &'static str,
    pub on: On,
}

/// One table feeds `action`, the footer and the `?` help, so none can drift.
/// Its order is the footer's priority: the fold keys follow the acts, and `n p`
/// follows the fold keys, as a header's footer lists them (6.2).
pub const KEYS: &[Key] = &[
    Key {
        keys: "h l  ← →",
        desc: "column",
        grp: Grp::Move,
        acts: &[Act::Left, Act::Right],
        hint: "",
        head: "",
        on: On::Tiles,
    },
    Key {
        keys: "j k  ↑ ↓",
        desc: "row",
        grp: Grp::Move,
        acts: &[Act::Up, Act::Down],
        hint: "",
        head: "",
        on: On::Both,
    },
    Key {
        keys: "⇥ ⇧⇥",
        desc: "next / previous agent",
        grp: Grp::Move,
        acts: &[Act::Next, Act::Prev],
        hint: "",
        head: "",
        on: On::Both,
    },
    Key {
        keys: "1-9",
        desc: "tile by number",
        grp: Grp::Move,
        acts: &[Act::Tile(0)],
        hint: "",
        head: "",
        on: On::Tiles,
    },
    Key {
        keys: "1-9",
        desc: "agent by its number on screen",
        grp: Grp::Move,
        acts: &[Act::Tile(0)],
        hint: "",
        head: "",
        on: On::List,
    },
    Key {
        keys: "g G",
        desc: "first / last",
        grp: Grp::Move,
        acts: &[Act::First, Act::Last],
        hint: "",
        head: "",
        on: On::Both,
    },
    Key {
        keys: "u",
        desc: "next blocked",
        grp: Grp::Move,
        acts: &[Act::NextNeeds],
        hint: "",
        head: "",
        on: On::Both,
    },
    Key {
        keys: "[ ]",
        desc: "page",
        grp: Grp::Move,
        acts: &[Act::PageUp, Act::PageDown],
        hint: "",
        head: "",
        on: On::Tiles,
    },
    Key {
        keys: "[ ]",
        desc: "scroll a screenful",
        grp: Grp::Move,
        acts: &[Act::PageUp, Act::PageDown],
        hint: "",
        head: "",
        on: On::List,
    },
    Key {
        keys: "↵",
        desc: "jump to this pane, close the board",
        grp: Grp::Act,
        acts: &[Act::Jump],
        hint: "jump",
        head: "",
        on: On::Tiles,
    },
    Key {
        keys: "↵",
        desc: "jump to this pane; on a header, fold / unfold",
        grp: Grp::Act,
        acts: &[Act::Jump],
        hint: "jump",
        head: "",
        on: On::List,
    },
    Key {
        keys: "a",
        desc: "answer / ask this agent",
        grp: Grp::Act,
        acts: &[Act::Ask],
        hint: "ask",
        head: "",
        on: On::Both,
    },
    Key {
        keys: "r",
        desc: "review its diff",
        grp: Grp::Act,
        acts: &[Act::Review],
        hint: "review",
        head: "",
        on: On::Both,
    },
    Key {
        keys: "f",
        desc: "panel for this pane",
        grp: Grp::Act,
        acts: &[Act::Panel],
        hint: "panel",
        head: "",
        on: On::Both,
    },
    Key {
        keys: "i",
        desc: "info for this pane",
        grp: Grp::Act,
        acts: &[Act::Info],
        hint: "info",
        head: "",
        on: On::Both,
    },
    Key {
        keys: "space",
        desc: "fold / unfold the group",
        grp: Grp::Fold,
        acts: &[Act::Toggle],
        hint: "fold",
        head: "fold",
        on: On::List,
    },
    Key {
        keys: "h ←",
        desc: "fold the group",
        grp: Grp::Fold,
        acts: &[Act::Fold],
        hint: "",
        head: "",
        on: On::List,
    },
    Key {
        keys: "l →",
        desc: "unfold, or enter an open group",
        grp: Grp::Fold,
        acts: &[Act::Unfold],
        hint: "",
        head: "open",
        on: On::List,
    },
    Key {
        keys: "-",
        desc: "fold all",
        grp: Grp::Fold,
        acts: &[Act::FoldAll],
        hint: "",
        head: "fold all",
        on: On::List,
    },
    Key {
        keys: "=",
        desc: "unfold all",
        grp: Grp::Fold,
        acts: &[Act::UnfoldAll],
        hint: "",
        head: "open all",
        on: On::List,
    },
    Key {
        keys: "s",
        desc: "toggle its subagent tree; on a header, all",
        grp: Grp::Fold,
        acts: &[Act::Tree],
        hint: "",
        head: "",
        on: On::List,
    },
    Key {
        keys: "n p",
        desc: "next / previous session",
        grp: Grp::Move,
        acts: &[Act::NextSess, Act::PrevSess],
        hint: "",
        head: "sessions",
        on: On::List,
    },
    Key {
        keys: "/",
        desc: "find: filter the list as you type",
        grp: Grp::Move,
        acts: &[Act::Find],
        hint: "find",
        head: "find",
        on: On::List,
    },
    Key {
        keys: "?",
        desc: "this help",
        grp: Grp::View,
        acts: &[Act::Help],
        hint: "keys",
        head: "keys",
        on: On::Both,
    },
    Key {
        keys: "v",
        desc: "tiles / list",
        grp: Grp::View,
        acts: &[Act::Layout],
        hint: "",
        head: "",
        on: On::Both,
    },
    Key {
        keys: "^L",
        desc: "refresh and sort",
        grp: Grp::View,
        acts: &[Act::Refresh],
        hint: "",
        head: "",
        on: On::Both,
    },
    Key {
        keys: "L",
        desc: "the layout saves: restore one, or save now",
        grp: Grp::View,
        acts: &[Act::Layouts],
        hint: "",
        head: "",
        on: On::Both,
    },
    Key {
        keys: "q esc ^C",
        desc: "close the board; esc clears a kept filter first",
        grp: Grp::View,
        acts: &[Act::Quit],
        hint: "close",
        head: "close",
        on: On::Both,
    },
];

/// The key's act in the layout on screen: `h` `l` fold in the list and move a
/// column in the tiles, tree-view convention against grid convention (9.1).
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
        C::Char('h') | C::Left if list => Act::Fold,
        C::Char('l') | C::Right if list => Act::Unfold,
        C::Char(' ') if list => Act::Toggle,
        C::Char('-') if list => Act::FoldAll,
        C::Char('=') if list => Act::UnfoldAll,
        C::Char('n') if list => Act::NextSess,
        C::Char('p') if list => Act::PrevSess,
        C::Char('/') if list => Act::Find,
        C::Char('s') if list => Act::Tree,
        C::Char('h') | C::Left => Act::Left,
        C::Char('l') | C::Right => Act::Right,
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
        Act::Tile(t) => (t.max(1) as usize - 1).min(last),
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

/// A list header's fold state. Local, as `PANE_MARK` is: theme.rs has no
/// fold glyph. The ascii tier borrows tree-view convention.
const FOLD_MARK: [(&str, &str); 2] = [("▾", "v"), ("▸", ">")];

pub(crate) fn fold_mark(g: &Glyphs, folded: bool) -> &'static str {
    let (u, a) = FOLD_MARK[usize::from(folded)];
    if g.ascii { a } else { u }
}

/// The tmux session a pane lives in: `wher` is `session:window`, and a
/// session name never holds a `:` (tmux swaps it for `_`).
pub fn session(p: &Pane) -> &str {
    p.wher.rsplit_once(':').map_or(p.wher.as_str(), |(s, _)| s)
}

fn window(p: &Pane) -> &str {
    p.wher.rsplit_once(':').map_or("", |(_, w)| w)
}

/// `▲` and `✕`: the rows a fold never hides (D4) and the hot band (D3). An
/// ended agent is neither, whatever it was left with (#301).
fn urgent(p: &Pane) -> bool {
    matches!(p.state, State::NeedsInput | State::Error) && !p.ended
}

/// D3, #3281: who needed you when the rows were sorted, then one group per session, all in the order of
/// `ps`. Each with its header's row.
fn groups(ps: &[Pane]) -> Vec<(Row, Vec<usize>)> {
    let mut gs: Vec<(Row, Vec<usize>)> = vec![];
    for (i, p) in ps.iter().enumerate() {
        let head = if p.raised { Row::Needs } else { Row::Head(session(p).to_string()) };
        match gs.iter_mut().find(|(h, _)| *h == head) {
            Some((_, v)) => v.push(i),
            None => gs.push((head, vec![i])),
        }
    }
    gs
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    /// #3281: the header over who needs you, always the first row. No key selects it, and it never folds
    Needs,
    /// a session's header
    Head(String),
    /// an index into the panes
    Agent(usize),
    /// #313: a subagent line under agent `.0`, `.1` indexing its `subs`
    Sub(usize, usize),
    /// the `✓ N done` line: agent `.0`'s `.1` done or stopped subagents past
    /// [`SUB_FOLD`], `.2` of them stopped by the user (#399); the line says
    /// `.1 - .2` done and `.2` stopped
    Done(usize, usize, usize),
    /// the `◌ N quiet` line (#361): agent `.0`'s `.1` subagents whose end is unknown
    Quiet(usize, usize),
    /// the `+N more` line: `.1` of agent `.0`'s subagents on no line
    More(usize, usize),
}

impl Row {
    /// A subagent tree's line, which no key selects (#313).
    pub fn tree(&self) -> bool {
        matches!(self, Row::Sub(..) | Row::Done(..) | Row::Quiet(..) | Row::More(..))
    }
}

/// A done or stopped subagent this long after it finished folds into its tree's
/// `✓ N done` line: after its `finished_at` (#338), else after a read first saw it
/// finished.
pub const SUB_FOLD: u64 = 120;
/// The most lines one agent's tree takes, its `+N more` included.
const TREE_MAX: usize = 5;

/// Where a subagent goes in its agent's tree.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Line,
    /// done or stopped for longer than [`SUB_FOLD`]: counted on the `✓ N done` line
    Old,
    /// its end unknown (#361): counted on the `◌ N quiet` line
    Quiet,
    /// first seen failed before the agent's newest prompt: an earlier turn's, on no
    /// line and off the badge
    Gone,
}

/// What the board has seen of the subagents across reads (#313), as one read
/// cannot say when a subagent failed or finished, and its prompt can be out of
/// the transcript's tail.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    /// unix seconds, set at each read: the subagent lines' ages and folds
    pub now: u64,
    /// pane id -> its newest prompt known, unix seconds
    prompts: HashMap<String, u64>,
    /// pane id -> sub id -> its state and when a read first saw it in that state
    first: HashMap<String, HashMap<String, (SubState, u64)>>,
}

impl Seen {
    pub fn at(now: u64) -> Self {
        Self { now, ..Self::default() }
    }

    /// One read's panes. A pane's newest prompt is the newest any read gave:
    /// `asked_since` is `None` once the prompt is out of the transcript's tail.
    /// A subagent's state is stamped when a read first sees it in that state; on
    /// the first read of its pane, an already done or failed one is stamped old
    /// (0) unless it started after the newest prompt. Gone panes are forgotten.
    pub fn observe(&mut self, ps: &[Pane]) {
        for p in ps {
            if let Some(q) = self.prompt(p) {
                self.prompts.insert(p.id.clone(), q);
            }
            // #2876: subagents not read yet are not seen yet, so their first read is a first sight
            if p.subs_unread.is_some() {
                continue;
            }
            let fresh = !self.first.contains_key(&p.id);
            let stamps: Vec<(String, (SubState, u64))> = p
                .subs
                .iter()
                .filter(|s| self.stamp(p, s).is_none())
                .map(|s| (s.id.clone(), (s.state, if fresh { self.unknown(p, s) } else { self.now })))
                .collect();
            let subs = self.first.entry(p.id.clone()).or_default();
            subs.retain(|id, _| p.subs.iter().any(|s| s.id == *id));
            subs.extend(stamps);
        }
        self.first.retain(|id, _| ps.iter().any(|p| p.id == *id));
        self.prompts.retain(|id, _| ps.iter().any(|p| p.id == *id));
    }

    /// The newest prompt known, unix seconds: this read's, or an earlier one's.
    fn prompt(&self, p: &Pane) -> Option<u64> {
        let this = p.asked_since.map(|a| self.now.saturating_sub(a));
        this.into_iter().chain(self.prompts.get(&p.id).copied()).max()
    }

    /// When a read first saw `s` in its state, if one did.
    fn stamp(&self, p: &Pane, s: &Sub) -> Option<u64> {
        let (st, t) = self.first.get(&p.id)?.get(&s.id)?;
        (*st == s.state).then_some(*t)
    }

    /// A first sight's stamp: now if it started after the newest prompt, else old.
    fn unknown(&self, p: &Pane, s: &Sub) -> u64 {
        match (s.started, self.prompt(p)) {
            (Some(t), Some(q)) if t > q => self.now,
            _ => 0,
        }
    }

    /// The stamp, or what the first read would give it.
    fn since(&self, p: &Pane, s: &Sub) -> u64 {
        self.stamp(p, s).unwrap_or_else(|| self.unknown(p, s))
    }
}

/// When `s` stopped working: its `finished_at` (#338), else when a read first saw
/// it in its state.
fn end_of(p: &Pane, s: &Sub, seen: &Seen) -> u64 {
    s.finished_at.unwrap_or_else(|| seen.since(p, s))
}

/// The agent's next turn is its next prompt: `asked_since` is the age of the newest
/// human prompt, which a subagent's `<task-notification>` report-back never moves.
/// A failure that ended before that prompt is an earlier turn's. Exhaustive, so a
/// new state fails to compile until it is placed.
fn place(p: &Pane, s: &Sub, seen: &Seen) -> Place {
    match s.state {
        SubState::Running => Place::Line,
        SubState::Failed if seen.prompt(p).is_some_and(|q| end_of(p, s, seen) < q) => Place::Gone,
        SubState::Failed => Place::Line,
        // a user's stop (#336) is not kept like a failure: it folds as a done one does
        SubState::Done | SubState::Stopped if seen.now.saturating_sub(end_of(p, s, seen)) > SUB_FOLD => Place::Old,
        SubState::Done | SubState::Stopped => Place::Line,
        // a teammate between turns is alive: it never folds
        SubState::Idle => Place::Line,
        // 15 minutes without a transcript write, past SUB_FOLD by definition, and the
        // most of a long session's (51 of 70 in one): one line holds them all
        SubState::EndUnknown => Place::Quiet,
    }
}

/// The badge's `(running, failed)`: a done subagent never counts. Running is
/// [`Pane::subs_running`], the rule `accounts switch` and `m` read too (#1984). A
/// failure leaves the count at the agent's next prompt, when it leaves the tree.
pub fn sub_counts(p: &Pane, seen: &Seen) -> (usize, usize) {
    let mut failed = 0;
    for s in p.subs.iter().filter(|s| place(p, s, seen) != Place::Gone) {
        match s.state {
            SubState::Failed => failed += 1,
            // running is `Pane::subs_running`'s; done, stopped by the user (#336), a
            // teammate between turns or an end nobody recorded (#361): none a failure
            SubState::Running | SubState::Done | SubState::Stopped | SubState::Idle | SubState::EndUnknown => {}
        }
    }
    (p.subs_running(), failed)
}

/// A stopped subagent's mark (#336), and an idle teammate's (#361): both East
/// Asian Width N, so one cell in every terminal (`■` is A). Local, as `PANE_MARK` is.
const SUB_STOP: (&str, &str) = ("∎", "=");
const SUB_IDLE: (&str, &str) = ("◦", "o");

/// A tree line's state glyph and role. Exhaustive, as every match on
/// `SubState` here is: a new state fails to compile until it is placed. An
/// ended agent's (#301) running and idle subagents are ended too. An end
/// nobody recorded (#361) takes the ended mark, neutral: it may still live.
fn sub_glyph(th: &Theme, p: &Pane, st: SubState) -> (&'static str, ratatui::style::Color) {
    let pick = |(u, a): (&'static str, &'static str)| if th.g.ascii { a } else { u };
    match st {
        SubState::Running | SubState::Idle if p.ended => (th.g.ended, th.meta),
        SubState::Running => (th.g.running, th.running),
        SubState::Failed => (th.g.error, th.error),
        SubState::Done => (th.g.done, th.done),
        SubState::Stopped => (pick(SUB_STOP), th.meta),
        SubState::Idle => (pick(SUB_IDLE), th.meta),
        SubState::EndUnknown => (th.g.ended, th.meta),
    }
}

/// Agent `i`'s tree with room for every line: the `✓ N done` and `◌ N quiet`
/// folds first, as their subagents are the oldest, then one line per subagent,
/// oldest first.
fn tree_lines(ps: &[Pane], i: usize, seen: &Seen) -> Vec<Row> {
    let p = &ps[i];
    let count = |k: Place| p.subs.iter().filter(|s| place(p, s, seen) == k).count();
    let mut out = vec![];
    let old = count(Place::Old);
    if old > 0 {
        // exhaustive, so a new state is placed here too (#399)
        let stopped = |st: SubState| match st {
            SubState::Stopped => true,
            SubState::Running | SubState::Idle | SubState::Failed | SubState::Done | SubState::EndUnknown => false,
        };
        let n = p
            .subs
            .iter()
            .filter(|s| place(p, s, seen) == Place::Old && stopped(s.state))
            .count();
        out.push(Row::Done(i, old, n));
    }
    let quiet = count(Place::Quiet);
    if quiet > 0 {
        out.push(Row::Quiet(i, quiet));
    }
    let lines = (0..p.subs.len()).filter(|&j| place(p, &p.subs[j], seen) == Place::Line);
    // #454: idle teammates after the rest, newest-active first, so a cut keeps the
    // ones that just spoke; the rest stay oldest first
    let (idle, rest): (Vec<usize>, Vec<usize>) = lines.partition(|&j| p.subs[j].state == SubState::Idle);
    let mut idle = idle;
    idle.sort_by_key(|&j| std::cmp::Reverse(p.subs[j].active_at.or(p.subs[j].started)));
    out.extend(rest.into_iter().chain(idle).map(|j| Row::Sub(i, j)));
    out
}

/// `lines` in `k` rows: when they do not fit, the last says how many subagents got none.
/// The fold rows give way first (#399): a live line outranks a count of old ones,
/// so the fold rows' counts join `+N more` before any live line is cut.
fn cut(lines: Vec<Row>, i: usize, k: usize) -> Vec<Row> {
    if lines.len() <= k {
        return lines;
    }
    let weight = |r: &Row| if let Row::Done(_, n, _) | Row::Quiet(_, n) = r { *n } else { 1 };
    let (folds, mut live): (Vec<Row>, Vec<Row>) = lines.into_iter().partition(|r| matches!(r, Row::Done(..) | Row::Quiet(..)));
    let keep = k.saturating_sub(1).min(live.len());
    let more = folds.iter().chain(&live[keep..]).map(weight).sum();
    live.truncate(keep);
    live.push(Row::More(i, more));
    live
}

/// The selectable row at or above `r`: a tree line gives way to its agent.
fn lift(rows: &[Row], r: usize) -> usize {
    let r = r.min(rows.len().saturating_sub(1));
    (0..=r).rev().find(|&k| rows.get(k).is_some_and(|row| !row.tree())).unwrap_or(r)
}

/// `r`, or the first agent for the row over who needs you, which nothing selects.
fn on_agent(rows: &[Row], r: usize) -> usize {
    r + usize::from(rows.get(r) == Some(&Row::Needs))
}

/// The rows on the list: each header, then its agents. A folded group keeps
/// every `▲` and `✕` row, so folding never hides an agent waiting on you (D4).
pub fn rows(ps: &[Pane], folds: &BTreeSet<String>) -> Vec<Row> {
    rows_with(ps, folds, "", false)
}

// ------------------------------------------------ find (D7, D21)

/// The word find reads for a state, the one the legend uses. An ended
/// agent's is `ended` (#301), which `find_match` reads instead.
pub fn state_word(s: State) -> &'static str {
    match s {
        State::NeedsInput => "needs",
        State::Error => "error",
        State::Running => "running",
        State::Done => "done",
        State::Unknown => "idle",
    }
}

/// #2976: what the board and the info screen say for another agent than Claude Code, whose state no
/// hook tells.
pub const NO_STATE: &str = "no known state";

/// The state word of agent `p`: [`ENDED`], [`NO_STATE`] or [`state_word`]'s.
fn pane_word(p: &Pane) -> &'static str {
    match p.state {
        _ if p.ended => ENDED,
        State::Unknown if p.other => NO_STATE,
        s => state_word(s),
    }
}

/// D7: every space-separated term is a substring, ignoring case, of one of
/// the session, the window index, the window name, the title, the bound job a
/// viewer row draws in its place (#460), the pane's name (#1409), its project, folder and worktree
/// (#3064), the state word, the message or doing line, or a subagent's type or description (#313). An empty
/// filter matches everything.
pub fn find_match(p: &Pane, filter: &str) -> bool {
    let word = pane_word(p);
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
        word,
        &p.msg,
        p.kind,
        &p.doing,
        &subs,
    ];
    // one line per field: a term holds no newline, so it never spans two
    let hay = fields.join("\n").to_lowercase();
    // #2876: subagents not read yet may hold any term, so their agent stays shown
    filter
        .to_lowercase()
        .split_whitespace()
        .all(|t| hay.contains(t) || p.subs_unread.is_some())
}

/// The longest filter the field takes; a `filter` line holds it whole.
const FILTER_MAX: usize = 200;

/// The rows under a filter: only matching agents, and a group with none is
/// hidden. While the field is open (`open`) every group with a match shows
/// unfolded, its fold kept for later; a kept filter folds as `rows` does.
pub fn rows_with(ps: &[Pane], folds: &BTreeSet<String>, filter: &str, open: bool) -> Vec<Row> {
    let open = open && !filter.trim().is_empty();
    let mut out = vec![];
    for (head, v) in groups(ps) {
        let hit: Vec<usize> = v.into_iter().filter(|&i| find_match(&ps[i], filter)).collect();
        if hit.is_empty() {
            continue;
        }
        let shut = !open && matches!(&head, Row::Head(s) if folds.contains(s));
        out.push(head);
        out.extend(hit.into_iter().filter(|&i| !shut || urgent(&ps[i])).map(Row::Agent));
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
    /// `↵`: close the field, keep the filter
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

/// What is open over the board, one at a time: it is drawn after the board and takes keys
/// before it.
enum Overlay {
    /// The info screen (#252), boxed: it is several times the ask popup's size.
    Info(Box<crate::info::Screen>),
    /// The ask popup (#1506) on the open ask of the agent `pane`.
    Ask { pane: String, popup: Popup },
}

impl Overlay {
    fn render(&self, f: &mut Frame, area: Rect, th: &Theme) -> crate::chrome::Drawn {
        match self {
            Overlay::Info(s) => crate::info::render(f, area, th, s),
            Overlay::Ask { popup, .. } => popup.render(f, area, th),
        }
    }

    /// The key's outcome: [`Step::Close`] closes the overlay, [`Step::Jump`] jumps to its pane.
    fn key(&mut self, th: &Theme, code: KeyCode, area: Rect) -> Step {
        match self {
            Overlay::Info(s) => match crate::info::key(s, th, code, area) {
                crate::info::Out::Stay => Step::Stay,
                crate::info::Out::Close => Step::Close,
            },
            Overlay::Ask { popup, .. } => popup.key(th, code, area),
        }
    }
}

/// What `a` does on the agent `p` (#1506): on a ▲ whose snapshot holds its open ask, the popup
/// on that ask; on another ▲ (a tool's permission prompt, a subagent's ask, an unread
/// transcript), the jump; on an agent not waiting, the note.
#[derive(Debug, PartialEq)]
pub enum AskGo<'a> {
    Popup(&'a crate::ask::model::Ask),
    Jump,
    NotWaiting,
}

/// [`AskGo`] for the agent `p`.
pub fn ask_go(p: &Pane) -> AskGo<'_> {
    match &p.ask {
        _ if !needs(p) => AskGo::NotWaiting,
        Some(a) => AskGo::Popup(a),
        None => AskGo::Jump,
    }
}

/// The step `esc` takes, first that applies (7.1): a failure note, the
/// overlay, the find field, the kept filter, the board.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EscStep {
    Note,
    Overlay,
    Field,
    Filter,
    Board,
}

pub fn esc_step(sticky_note: bool, overlay: bool, field: bool, filter: bool) -> EscStep {
    if sticky_note {
        EscStep::Note
    } else if overlay {
        EscStep::Overlay
    } else if field {
        EscStep::Field
    } else if filter {
        EscStep::Filter
    } else {
        EscStep::Board
    }
}

/// The selection is an identity, never an index (D5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sel {
    Pane(String),
    Head(String),
}

/// The list's state: the selection, the viewport and the folds. Every method
/// takes the panes, so a refresh and a key go through the same rules.
#[derive(Clone, Debug, PartialEq)]
pub struct Nav {
    pub sel: Sel,
    /// the first row on screen
    pub top: usize,
    /// folded sessions; nothing unfolds by itself (D4)
    pub folds: BTreeSet<String>,
    /// the row the selection was last placed on
    row: usize,
    /// its session and its offset under that header, for D5's fallback
    at: (String, usize),
    /// no row yet: the first placement scrolls only as far as it must
    placed: bool,
    /// the find filter, typed or kept (D7); empty is no filter
    pub filter: String,
    /// the find field is open and has the keys
    pub field: bool,
    /// #313: the agents whose subagent tree is open, by pane id. Memory only,
    /// never `board.state`: nothing unfolds by itself (D4)
    pub trees: BTreeSet<String>,
    /// #313: the read's clock and what earlier reads saw of the subagents
    pub seen: Seen,
    /// the list rows on screen at the last placement, net of the field
    room: usize,
}

/// A wheel notch on the list, in rows.
const WHEEL: usize = 3;

/// The list rows a screen of `area` shows.
pub fn list_room(area: Rect) -> usize {
    chrome::areas(area, true).rows()
}

/// `n` steps along `ks` (sorted rows) from `r`, wrapping; `None` when empty.
fn cycle(ks: &[usize], r: usize, fwd: bool) -> Option<usize> {
    if fwd {
        ks.iter().find(|&&k| k > r).or(ks.first()).copied()
    } else {
        ks.iter().rev().find(|&&k| k < r).or(ks.last()).copied()
    }
}

/// The viewport's first row: in the list, with selection `r` on screen, and never
/// a tree line (#313), so a tree shows under its agent. A top on one goes up to the
/// agent when `r` still fits, else down past the tree; `r` is never a tree line.
pub fn view_top(rows: &[Row], top: usize, r: usize, room: usize) -> usize {
    let room = room.max(1);
    let mut top = top.min(rows.len().saturating_sub(room));
    if r < top {
        top = r;
    } else if r >= top + room {
        top = r + 1 - room;
    }
    // the first header has no key of its own, so it shows with the first agent
    if top == 1 && r < room && rows[0] == Row::Needs {
        top = 0;
    }
    // a guard: the budget adds tree lines only to a list that fits, where top is
    // 0, so no list reaches this today; it holds if that rule ever loosens
    if rows.get(top).is_some_and(Row::tree) {
        let up = lift(rows, top);
        top = if r < up + room {
            up
        } else {
            (top..r).find(|&k| !rows[k].tree()).unwrap_or(r)
        };
    }
    top
}

impl Nav {
    /// The redraw gate's part for the open trees: their lines, printed ages and
    /// tokens, which the data's hash skips or keeps only by the thousand (#313).
    pub fn tree_gate(&self, ps: &[Pane]) -> String {
        let mut out = String::new();
        for r in self.rows(ps).iter().filter(|r| r.tree()) {
            out.push_str(&format!("{r:?}"));
            if let Row::Sub(i, j) = r {
                let s = &ps[*i].subs[*j];
                out.push_str(&age_of(&ps[*i], s, self.seen.now));
                out.push_str(&fmt_tokens(s.tokens));
            }
            if let Row::Quiet(i, _) = r {
                out.push_str(&quiet_age(&ps[*i], self.seen.now));
            }
        }
        out
    }

    pub fn new(sel: Sel, folds: BTreeSet<String>) -> Self {
        Self {
            sel,
            top: 0,
            folds,
            row: 0,
            at: (String::new(), 0),
            placed: false,
            filter: String::new(),
            field: false,
            trees: BTreeSet::new(),
            seen: Seen::default(),
            room: 0,
        }
    }

    /// The rows on screen: the folds, under the filter when there is one, and the
    /// open trees in the room of the last placement.
    pub fn rows(&self, ps: &[Pane]) -> Vec<Row> {
        self.rows_in(ps, self.room)
    }

    /// Whether agent `id`'s tree gets a line, open, in the room of the last
    /// placement: not in a folded group, nor in a list with no slack (#313).
    pub fn shows(&self, ps: &[Pane], id: &str) -> bool {
        let mut trees = self.trees.clone();
        trees.insert(id.to_string());
        self.rows_for(ps, self.room, &trees)
            .iter()
            .any(|r| matches!(r, Row::Sub(i, _) | Row::Done(i, ..) | Row::Quiet(i, _) | Row::More(i, _) if ps[*i].id == id))
    }

    /// The rows in `room`, net of the field. Tree lines take only the rows the list
    /// leaves empty, and at most half of `room`, so they never push a row off
    /// screen (#313). The selected agent's tree gets them first, then the blocked
    /// agents', then the rest in board order; a tree with fewer than it wants ends
    /// in `+N more`, and one with none shows its badge only. A folded group's trees
    /// stay shut.
    fn rows_in(&self, ps: &[Pane], room: usize) -> Vec<Row> {
        self.rows_for(ps, room, &self.trees)
    }

    /// [`Nav::rows_in`] with `trees` open.
    fn rows_for(&self, ps: &[Pane], room: usize, trees: &BTreeSet<String>) -> Vec<Row> {
        let base = rows_with(ps, &self.folds, &self.filter, self.field);
        let budget = room.saturating_sub(base.len()).min(room / 2);
        if budget == 0 || trees.is_empty() {
            return base;
        }
        let shut = |i: usize| !ps[i].raised && self.folds.contains(session(&ps[i])) && !(self.field && self.filtering());
        let sel = match &self.sel {
            Sel::Pane(id) => Some(id.as_str()),
            Sel::Head(_) => None,
        };
        let mut want: Vec<(usize, usize)> = base
            .iter()
            .enumerate()
            .filter_map(|(k, r)| match r {
                Row::Agent(i) if trees.contains(&ps[*i].id) && !shut(*i) => Some((k, *i)),
                _ => None,
            })
            .collect();
        want.sort_by_key(|&(k, i)| (Some(ps[i].id.as_str()) != sel, !needs(&ps[i]), k));
        let mut left = budget;
        let mut got: HashMap<usize, Vec<Row>> = HashMap::new();
        for (_, i) in want {
            let lines = tree_lines(ps, i, &self.seen);
            let k = lines.len().min(TREE_MAX).min(left);
            if k > 0 {
                left -= k;
                got.insert(i, cut(lines, i, k));
            }
        }
        let mut out = Vec::with_capacity(base.len() + budget - left);
        for r in base {
            let tree = if let Row::Agent(i) = r { got.remove(&i) } else { None };
            out.push(r);
            out.extend(tree.into_iter().flatten());
        }
        out
    }

    /// The rows the list shows in `room`: the open field and the empty row under it take two.
    pub fn fit(&self, room: usize) -> usize {
        room.saturating_sub(if self.field { 2 } else { 0 })
    }

    /// A filter is set, typed or kept.
    pub fn filtering(&self) -> bool {
        !self.filter.trim().is_empty()
    }

    /// `/`: open the field on the filter there is, so a kept one is edited.
    pub fn open_find(&mut self, ps: &[Pane], room: usize) {
        self.field = true;
        self.settle(ps, room);
    }

    /// `esc` on a kept filter, or the field's `esc`: no filter, no field. The
    /// selection stays on the agent it was on.
    pub fn clear_find(&mut self, ps: &[Pane], room: usize) {
        self.filter.clear();
        self.field = false;
        self.settle(ps, room);
    }

    /// One key in the field. Close, Help and Refresh are the caller's.
    pub fn find_act(&mut self, k: FindKey, ps: &[Pane], room: usize) {
        match k {
            FindKey::Type(c) if self.filter.len() + c.len_utf8() <= FILTER_MAX => self.filter.push(c),
            FindKey::Back => {
                self.filter.pop();
            }
            FindKey::Clear => self.filter.clear(),
            FindKey::Move(a) => return self.act(a, ps, room),
            FindKey::Keep => {
                self.field = false;
                if !self.filtering() {
                    self.filter.clear();
                }
                // a pick from find that lands in a folded group unfolds it (D4); with no
                // match, or an empty field, nothing was picked and no fold opens
                if self.filtering()
                    && let Sel::Pane(id) = &self.sel
                    && let Some(p) = ps.iter().find(|p| p.id == *id)
                    && find_match(p, &self.filter)
                {
                    self.folds.remove(session(p));
                }
            }
            FindKey::Cancel => return self.clear_find(ps, room),
            _ => return,
        }
        self.settle(ps, room);
    }

    /// The selection's row: by identity; a pane a fold hides, its header; a
    /// pane that is gone, the row now at its place in its session, else that
    /// session's header; else the first row (D5). Pure, so render can call it.
    pub fn find(&self, rows: &[Row], ps: &[Pane]) -> usize {
        let head = |s: &str| rows.iter().position(|r| matches!(r, Row::Head(h) if h == s));
        let first = || rows.iter().position(|r| matches!(r, Row::Agent(_)));
        let hit = match &self.sel {
            Sel::Pane(id) => rows
                .iter()
                .position(|r| matches!(r, Row::Agent(i) if ps[*i].id == *id))
                .or_else(|| match ps.iter().find(|p| p.id == *id) {
                    // the filter hid it: the first match, as the list narrows (D7)
                    Some(p) if !find_match(p, &self.filter) => first().or_else(|| head(session(p))),
                    Some(p) => head(session(p)),
                    None => None,
                }),
            Sel::Head(s) => head(s),
        };
        hit.or_else(|| {
            let (s, k) = &self.at;
            // no session has an empty name: that place was among who needs you
            let h = if s.is_empty() {
                rows.iter().position(|r| *r == Row::Needs)
            } else {
                head(s)
            }?;
            let end = rows[h + 1..]
                .iter()
                .position(|r| matches!(r, Row::Head(_)))
                .map_or(rows.len(), |e| h + 1 + e);
            Some(if h + k < end { h + k } else { h })
        })
        .map(|r| on_agent(rows, r))
        .unwrap_or_else(|| on_agent(rows, 0))
    }

    /// Make row `r` the selection, and remember where it sat: a tree line's
    /// agent, as no tree line is selected (#313).
    fn put(&mut self, rows: &[Row], ps: &[Pane], r: usize) {
        let r = on_agent(rows, lift(rows, r));
        let Some(row) = rows.get(r) else { return };
        self.sel = match row {
            Row::Needs => return,
            Row::Head(s) => Sel::Head(s.clone()),
            Row::Agent(i) | Row::Sub(i, _) | Row::Done(i, ..) | Row::Quiet(i, _) | Row::More(i, _) => Sel::Pane(ps[*i].id.clone()),
        };
        let h = rows[..=r].iter().rposition(|r| matches!(r, Row::Head(_) | Row::Needs)).unwrap_or(0);
        self.at = match &rows[h] {
            Row::Head(s) => (s.clone(), r - h),
            _ => (String::new(), r - h),
        };
        self.row = r;
    }

    /// Keep the viewport in the list and the selection in the viewport.
    fn clamp(&mut self, rows: &[Row], room: usize) {
        self.top = view_top(rows, self.top, self.row, room);
    }

    /// Re-place the selection after the rows changed under it, a refresh or a
    /// fold: by identity, on the screen row it had where that fits, so the
    /// viewport moves and the cursor does not (D5).
    pub fn settle(&mut self, ps: &[Pane], room: usize) {
        self.seen.observe(ps);
        self.settle_in(ps, self.fit(room));
    }

    /// #3281: select agent `id` once the rows were sorted, with the first rows on screen where it fits.
    pub fn go(&mut self, id: String, ps: &[Pane], room: usize) {
        self.sel = Sel::Pane(id);
        (self.top, self.placed) = (0, false);
        self.settle(ps, room);
    }

    /// `settle` with `room` already net of the field.
    fn settle_in(&mut self, ps: &[Pane], room: usize) {
        self.room = room;
        // a tree whose subagents went (`/clear`) shuts, so the next ones do not reopen it; one not
        // read yet (#2876) stays open
        self.trees
            .retain(|id| ps.iter().any(|p| p.id == *id && (!p.subs.is_empty() || p.subs_unread.is_some())));
        let rows = self.rows(ps);
        let r = self.find(&rows, ps);
        if self.placed {
            let screen = self.row.saturating_sub(self.top);
            self.top = r.saturating_sub(screen);
        }
        self.placed = !rows.is_empty();
        self.put(&rows, ps, r);
        self.clamp(&rows, room);
    }

    /// The selection's session and whether it is a header.
    fn group_of(&self, rows: &[Row], ps: &[Pane], r: usize) -> Option<(String, bool)> {
        match rows.get(r)? {
            Row::Needs => None,
            Row::Head(s) => Some((s.clone(), true)),
            Row::Agent(i) | Row::Sub(i, _) | Row::Done(i, ..) | Row::Quiet(i, _) | Row::More(i, _) => {
                Some((session(&ps[*i]).to_string(), false))
            }
        }
    }

    /// What has the keys, for the footer.
    pub fn focus(&self, ps: &[Pane]) -> Focus {
        let rows = self.rows(ps);
        match rows.get(self.find(&rows, ps)) {
            Some(Row::Head(s)) => Focus::Head(self.folds.contains(s)),
            Some(Row::Agent(i)) => Focus::Agent(needs(&ps[*i])),
            _ => Focus::Agent(false),
        }
    }

    /// The selected agent; `None` on a header.
    pub fn pane<'p>(&self, ps: &'p [Pane]) -> Option<&'p Pane> {
        let rows = self.rows(ps);
        match rows.get(self.find(&rows, ps)) {
            Some(Row::Agent(i)) => Some(&ps[*i]),
            _ => None,
        }
    }

    /// A tap on row `i` of the list selects it, a tree line its agent. True when it was selected already.
    pub fn tap(&mut self, i: usize, ps: &[Pane], room: usize) -> bool {
        self.room = self.fit(room);
        let rows = self.rows(ps);
        let (was, r) = (self.find(&rows, ps), lift(&rows, i.min(rows.len().saturating_sub(1))));
        self.put(&rows, ps, r);
        self.clamp(&rows, self.room);
        r == was
    }

    /// A wheel notch scrolls the list, and the selection stays on screen.
    pub fn wheel(&mut self, down: bool, ps: &[Pane], room: usize) {
        self.room = self.fit(room);
        let (rows, room) = (self.rows(ps), self.room.max(1));
        let r = self.find(&rows, ps);
        let top = view_top(&rows, self.top, r, room);
        self.top = if down {
            (top + WHEEL).min(rows.len().saturating_sub(room))
        } else {
            top.saturating_sub(WHEEL)
        };
        self.put(&rows, ps, r.clamp(self.top, self.top + room - 1));
        self.clamp(&rows, room);
    }

    /// One key on the list, `room` rows on screen (D4, D6).
    pub fn act(&mut self, a: Act, ps: &[Pane], room: usize) {
        self.room = self.fit(room);
        let rows = self.rows(ps);
        let Some(last) = rows.len().checked_sub(1) else { return };
        let room = self.fit(room).max(1);
        // the viewport render draws, which a resize may have moved
        let r = self.find(&rows, ps);
        self.row = r;
        self.clamp(&rows, room);
        let agents: Vec<usize> = (0..rows.len()).filter(|&k| matches!(rows[k], Row::Agent(_))).collect();
        let heads: Vec<usize> = (0..rows.len()).filter(|&k| matches!(rows[k], Row::Head(_))).collect();
        let to = match a {
            // a tree line is never selected (#313): `put` gives one to its agent,
            // which is ↑'s row, and ↓ steps over the tree
            Act::Up => Some(r.saturating_sub(1)),
            Act::Down => (r + 1..=last).find(|&k| !rows[k].tree()).or(Some(r)),
            Act::First => Some(0),
            Act::Last => Some(last),
            Act::Next => cycle(&agents, r, true),
            Act::Prev => cycle(&agents, r, false),
            Act::NextSess => cycle(&heads, r, true),
            Act::PrevSess => cycle(&heads, r, false),
            Act::NextNeeds => {
                let needs: Vec<usize> = agents
                    .iter()
                    .copied()
                    .filter(|&k| matches!(rows[k], Row::Agent(i) if needs(&ps[i])))
                    .collect();
                cycle(&needs, r, true)
            }
            // the Nth agent row on screen, never an absolute number (D6)
            Act::Tile(n) => agents
                .iter()
                .copied()
                .filter(|&k| k >= self.top && k < self.top + room)
                .nth(usize::from(n.max(1)) - 1),
            Act::PageUp | Act::PageDown => {
                // a screenful; the selection only clamps to stay on screen
                self.top = if a == Act::PageUp {
                    self.top.saturating_sub(room)
                } else {
                    (self.top + room).min(rows.len().saturating_sub(room))
                };
                let k = r.clamp(self.top, (self.top + room - 1).min(last));
                self.put(&rows, ps, k);
                // a guard, as in view_top: a no-op while trees show only in a list that fits
                self.clamp(&rows, room);
                return;
            }
            Act::Fold | Act::Unfold | Act::Toggle | Act::FoldAll | Act::UnfoldAll => {
                return self.fold(a, &rows, ps, r, room);
            }
            Act::Tree => return self.tree(&rows, ps, r, room),
            _ => None,
        };
        let Some(t) = to else { return };
        self.put(&rows, ps, t);
        // a digit or `u` that lands in a folded group unfolds it (D4)
        if matches!(a, Act::Tile(_) | Act::NextNeeds)
            && !matches!(rows[t], Row::Agent(i) if ps[i].raised)
            && let Some((s, _)) = self.group_of(&rows, ps, t)
            && self.folds.remove(&s)
        {
            return self.settle_in(ps, room);
        }
        self.clamp(&rows, room);
    }

    /// `s` (#313): an agent's tree, or on a header every tree in its session: one
    /// shut opens them all, else all shut. Only agents with subagents have one.
    fn tree(&mut self, rows: &[Row], ps: &[Pane], r: usize, room: usize) {
        match rows.get(r) {
            // only a tree that gets a line: the caller says why not
            Some(Row::Agent(i)) if self.shows(ps, &ps[*i].id) => {
                let id = &ps[*i].id;
                if !self.trees.remove(id) {
                    self.trees.insert(id.clone());
                }
            }
            Some(Row::Head(s)) => {
                let ids: Vec<&String> = ps.iter().filter(|p| session(p) == s && !p.subs.is_empty()).map(|p| &p.id).collect();
                if ids.iter().all(|id| self.trees.contains(*id)) {
                    ids.into_iter().for_each(|id| {
                        self.trees.remove(id);
                    });
                } else {
                    self.trees.extend(ids.into_iter().cloned());
                }
            }
            _ => return,
        }
        self.settle_in(ps, room);
    }

    fn fold(&mut self, a: Act, rows: &[Row], ps: &[Pane], r: usize, room: usize) {
        let Some((s, on_head)) = self.group_of(rows, ps, r) else { return };
        let folded = self.folds.contains(&s);
        match a {
            // on an open header, `l` enters the group
            Act::Unfold if on_head && !folded => {
                if let Some(Row::Agent(_)) = rows.get(r + 1) {
                    self.put(rows, ps, r + 1);
                    self.clamp(rows, room);
                }
                return;
            }
            Act::Unfold => {
                self.folds.remove(&s);
            }
            Act::Fold => {
                self.folds.insert(s);
            }
            Act::Toggle if folded => {
                self.folds.remove(&s);
            }
            Act::Toggle => {
                self.folds.insert(s);
            }
            Act::FoldAll => self.folds.extend(rows.iter().filter_map(|r| match r {
                Row::Head(h) => Some(h.clone()),
                _ => None,
            })),
            _ => self.folds.clear(),
        }
        // a selected agent the fold hid gives way to its header (find's rule)
        self.settle_in(ps, room);
    }
}

/// The subagent badge (#313), running and failed only, the wider that fits `left`
/// with a column of air: `✦2·1✕`, then their total `✦3`. The failed role when one
/// failed, else the running one. `None` with none running or failed, done ones
/// or not, or with no room. Subagents not read yet (#2876) draw `✦…`, meta: their count is
/// unknown, and the hook's may be stale.
fn badge(p: &Pane, th: &Theme, left: usize, seen: &Seen) -> Option<Span<'static>> {
    let g = &th.g;
    if p.subs_unread.is_some() {
        let t = format!("{}{}", g.sub, g.ellipsis);
        return (t.width() < left).then(|| Span::styled(format!(" {t}"), Style::new().fg(th.meta)));
    }
    let (r, f) = sub_counts(p, seen);
    if r + f == 0 {
        return None;
    }
    let wide = match f {
        0 => format!("{}{r}", g.sub),
        _ => format!("{}{r}{}{f}{}", g.sub, g.dot, g.error),
    };
    let total = format!("{}{}", g.sub, r + f);
    // #301: an ended agent's badge is meta and dim, as the rest of its row
    let st = match (p.ended, f) {
        (true, _) => Style::new().fg(th.meta).add_modifier(Modifier::DIM),
        (false, 1..) => Style::new().fg(th.error),
        (false, 0) => Style::new().fg(th.running),
    };
    let t = [wide, total].into_iter().find(|t| t.width() < left)?;
    Some(Span::styled(format!(" {t}"), st))
}

/// The list row's extra cells (#253), drawn between the message and the age:
/// the subagent badge (#313), the spent notice (#2673), the diff stat, then the
/// branch (the review mark is the leading column's). `room` is the width they may take, which
/// `agent_row` sizes so the name keeps its own width and the message [`MSG_MIN`]. A cell that does
/// not fit is dropped, with every cell to its right. The branch cell is [`loc_cell`]'s. A row with no loc,
/// `no repo`, [`facts::UNRESOLVED`] (#2094), [`facts::GIT_SLOW`] (#2363) while
/// rev-parse has not answered, [`facts::GIT_TIMED_OUT`] (#2367) when rev-parse ran past
/// its limit, or [`facts::GIT_UNWAITED`] (#2459) when its wait failed, has none. A blank
/// stat ([`facts::GIT_PENDING`], a first scan under `GIT_WAIT` old) takes no cell. The facts come off `Pane`,
/// filled on the fetch thread by `data::fleet`: nothing here forks. `folder` is whether the row's
/// label shows the pane's folder.
pub fn row_extra(p: &Pane, th: &Theme, room: u16, seen: &Seen, folder: bool) -> Vec<Span<'static>> {
    let g = &th.g;
    let stat = facts::stat_text(&p.loc, &p.pm);
    let stat_c = match stat.as_str() {
        "clean" | "no repo" | "?" | facts::UNRESOLVED | facts::GIT_SLOW | facts::GIT_TIMED_OUT | facts::GIT_UNWAITED => th.meta,
        _ => th.running,
    };
    let mut left = room as usize;
    let mut out: Vec<Span<'static>> = badge(p, th, left, seen).into_iter().collect();
    left -= out.iter().map(|s| s.content.width()).sum::<usize>();
    let fits = |t: &str, left: usize| t.width() < left;
    if let Some(mark) = panel_mark(p, th).filter(|m| m.content.width() < left) {
        left -= mark.content.width() + 1;
        out.extend([Span::raw(" "), mark]);
    }
    // #2673: the spent notice, after the badge
    if spent_shown(p) {
        if !fits(SPENT_WORD, left) {
            return out;
        }
        out.push(Span::styled(format!(" {SPENT_WORD}"), Style::new().fg(th.error)));
        left -= SPENT_WORD.width() + 1;
    }
    let left = if stat.is_empty() {
        left
    } else if fits(&stat, left) {
        out.push(Span::styled(format!(" {stat}"), Style::new().fg(stat_c)));
        left - stat.width() - 1
    } else {
        return out;
    };
    if let Some(cell) = loc_cell(p, g, left, folder) {
        out.push(Span::styled(format!(" {cell}"), Style::new().fg(th.label)));
    }
    out
}

/// The row's branch cell (#253, #312) in `left` cells, its leading space counted: the first
/// of these that fits. `⑂branch`, plus ` · wt name` in a linked worktree whose name is not the
/// folder the row's label shows (`folder`, [`shown_label`]); the name cut to at least one character; then
/// `⑂branch` alone. None when not even that fits, or when the pane's `loc` names no branch. The
/// branch and the worktree name are each cut to 16 cells first, and none is cut further but the
/// worktree name. The repo is the row's project (#3064), so the cell does not say it again.
fn loc_cell(p: &Pane, g: &Glyphs, left: usize, folder: bool) -> Option<String> {
    let fits = |t: &str| t.width() < left;
    let br = facts::branch(&p.loc);
    if br.is_empty() {
        return None;
    }
    let cell = format!("{}{}", branch_mark(g, br), g.trunc_middle(br, 16));
    let wt = Some(facts::worktree(&p.loc))
        .filter(|w| !folder || *w != place_of(p).1)
        .unwrap_or_default();
    let sep = format!(" {} wt ", g.dot);
    let full = if wt.is_empty() {
        cell.clone()
    } else {
        format!("{cell}{sep}{}", g.trunc_middle(wt, 16))
    };
    let fit = left.saturating_sub(1 + cell.width() + sep.width());
    if fits(&full) {
        Some(full)
    } else if !wt.is_empty() && fit > g.ellipsis.width() && g.trunc_middle(wt, fit) != g.ellipsis {
        // a cut keeps at least one character beside the ellipsis; a wide
        // first character that cannot fit leaves only the ellipsis: drop it
        Some(format!("{cell}{sep}{}", g.trunc_middle(wt, fit)))
    } else if fits(&cell) {
        Some(cell)
    } else {
        None
    }
}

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

/// The pane as the board names it, in `w` cells (#3064): `name · project/folder · description`,
/// for the row, the tile and the header, and whether the folder is in it. With no description, the
/// title of [`Pane::full_label`] stands there, unless it says only the name, the folder or
/// the project again, or that there is none.
///
/// When it is too wide, a pane with a name has the description cut first, then it goes, then the
/// folder, then the project. The name stays to the last, and is cut in its middle, so that two
/// names that differ only at the end stay apart. In a pane with none the title tells it from the
/// others of its project, so the project goes first, then the folder, and the title is cut last.
/// With no title either, the folder stays to the last.
///
/// #460: a viewer pane bound to a background job has `→ <job>` right after its name and no
/// description, so a bind to the wrong job is plain to see.
fn shown_label(p: &Pane, g: &Glyphs, w: usize) -> (String, bool) {
    let sep = format!(" {} ", g.dot);
    let join = |parts: &[&str]| parts.iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(&sep);
    let job = if p.job.is_empty() {
        String::new()
    } else {
        format!("{} {}", g.arrow, p.job)
    };
    let name = join(&[&p.role, &job]);
    let (project, folder) = place_of(p);
    let title = p.full_label().title;
    let known = title == p.role || !project.is_empty() && [crate::data::NO_TITLE, &project, &folder].contains(&title.as_str());
    let desc = if job.is_empty() && !known { title } else { String::new() };
    let whole = if folder.is_empty() {
        project.clone()
    } else {
        format!("{project}/{folder}")
    };
    if name.is_empty() {
        let near = if folder.is_empty() { &project } else { &folder };
        return [(join(&[&whole, &desc]), true), (join(&[near, &desc]), true)]
            .into_iter()
            .find(|(s, _)| s.width() <= w)
            .unwrap_or_else(|| match desc.is_empty() {
                true => (g.trunc_middle(near, w), near.width() <= w),
                false => (g.trunc(&desc, w), false),
            });
    }
    let head = join(&[&name, &whole]);
    let room = w.saturating_sub(head.width() + sep.width());
    // a cut keeps at least one character beside the ellipsis
    let desc = if desc.width() <= room || room > g.ellipsis.width() {
        g.trunc(&desc, room)
    } else {
        String::new()
    };
    [(join(&[&head, &desc]), true), (join(&[&name, &project]), false)]
        .into_iter()
        .find(|(s, _)| s.width() <= w)
        .unwrap_or_else(|| {
            // the job is cut at its end, as a title is, while the pane's own name fits beside it
            let room = w.saturating_sub(if p.role.is_empty() { 0 } else { p.role.width() + sep.width() });
            let short = if !job.is_empty() && room > g.arrow.width() + 1 + g.ellipsis.width() {
                join(&[&p.role, &g.trunc(&job, room)])
            } else {
                g.trunc_middle(&name, w)
            };
            (short, false)
        })
}

/// The width the rows' name column asks for: the widest [`shown_label`] in the fleet.
fn label_w(ps: &[Pane], g: &Glyphs) -> usize {
    ps.iter().map(|p| shown_label(p, g, usize::MAX).0.width()).max().unwrap_or(0)
}

/// The mark before a branch name: ascii's is `@`, which a detached HEAD's
/// `@sha` already starts with.
fn branch_mark(g: &Glyphs, br: &str) -> &'static str {
    match (g.ascii, br.starts_with('@')) {
        (false, _) => "⑂",
        (true, false) => "@",
        (true, true) => "",
    }
}

/// The window index column: as wide as the widest index in the fleet.
fn win_w(ps: &[Pane]) -> usize {
    ps.iter().map(|p| window(p).width()).max().unwrap_or(1).max(1)
}

/// The selected row's text: bold, and fg, never the dim role (#3238). Under NO_COLOR, where every
/// role is Reset, it is reverse video, which reads with no colour at all.
fn band(st: Style, sel: bool, th: &Theme) -> Style {
    if !sel {
        return st;
    }
    // Reset, the default colour, is NO_COLOR's every role
    if th.sel == Default::default() {
        st.fg(th.value).add_modifier(Modifier::REVERSED)
    } else {
        st.fg(th.value).add_modifier(Modifier::BOLD)
    }
}

/// #3062: the pane's open panel, and its call: running, answered, back with a question, or failed.
fn panel_mark(p: &Pane, th: &Theme) -> Option<Span<'static>> {
    let g = &th.g;
    let (call, c) = match p.panel.as_str() {
        "open" => ("", th.meta),
        "running" => (g.running, th.running),
        "done" => (g.done, th.done),
        "asks" => ("?", th.needs),
        "error" => (g.error, th.error),
        _ => return None,
    };
    Some(Span::styled(format!("{}{call}", g.panel), Style::new().fg(c)))
}

/// The least a row's message keeps: the start of what a waiting agent asks, at 40 columns too.
const MSG_MIN: usize = 8;

/// One agent row (6.1): `▎ 1 ▲◆ 0 Builder · api  Do you want…  4m12◂`.
#[allow(clippy::too_many_arguments)]
fn agent_row(
    p: &Pane,
    num: Option<usize>,
    sel: bool,
    active: bool,
    ww: usize,
    lw: usize,
    w: usize,
    seen: &Seen,
    th: &Theme,
) -> Line<'static> {
    let g = &th.g;
    let (gl, gl_c) = glyph(th, p);
    let (rv, rv_c) = th.review_mark(&p.review);
    // `▎ 1 ▲◆ ` + window + ` ` + name + ` ` + msg + extra + ` ` + rail + mark
    let fixed = 7 + ww + 1 + 1 + 1 + RAIL_W + 1;
    let flex0 = w.saturating_sub(fixed);
    // the name's own width, at least 6, and the start of a bound job (#460), never so much that
    // the message keeps under MSG_MIN
    let role_w = if p.role.is_empty() { 0 } else { p.role.width() + g.dot.width() + 2 };
    let own = if p.job.is_empty() {
        p.role.width().max(6)
    } else {
        role_w + g.arrow.width() + 1 + 6
    };
    let own = own.min(flex0.saturating_sub(MSG_MIN));
    // the cells take a third of what the name and message would share, and nothing of either's least
    let extra_room = (flex0 / 3).min(flex0.saturating_sub(own + MSG_MIN)) as u16;
    let fill = |folder: bool| {
        let extra = row_extra(p, th, extra_room, seen, folder);
        let flex = flex0.saturating_sub(extra.iter().map(|s| s.content.width()).sum());
        // #3064: as wide as the widest row asks, up to half of what name and message share
        let name_w = lw.min(flex / 2).min(flex.saturating_sub(MSG_MIN)).max(own);
        (extra, flex.saturating_sub(name_w), name_w, shown_label(p, g, name_w))
    };
    // a label with no room for the folder leaves the worktree's name to the branch cell
    let mut row = fill(true);
    if !row.3.1 {
        row = fill(false);
    }
    let (extra, msg_w, name_w, (label, _)) = row;
    let msg = match p.state {
        _ if p.ended => ENDED.to_string(),
        State::Unknown => g.trunc(pane_word(p), msg_w),
        _ if does(p).is_empty() => g.trunc(g.dash, msg_w),
        _ => g.trunc(&does(p), msg_w),
    };
    // idle has no age worth reading: the word says it (6.1)
    let age = match p.state {
        State::Unknown => String::new(),
        _ => p.since.map(fmt_dur).unwrap_or_default(),
    };
    let rail_c = match (needs(p), p.since) {
        (true, Some(s)) if s >= 300 => th.needs,
        (true, Some(s)) if s >= 60 => th.error,
        _ => th.meta,
    };
    let text_c = if dimmed(p) { th.quote } else { th.value };
    // #301: the whole row, the name too; DIM besides the colour, off the band (D17)
    let (name_c, dim) = if p.ended && !sel {
        (th.quote, Modifier::DIM)
    } else {
        (th.value, Modifier::empty())
    };
    let num = num.map_or(" ".to_string(), |n| n.to_string());
    let mut spans = vec![
        Span::styled(if sel { g.active } else { " " }, Style::new().fg(th.accent)),
        Span::styled(" ", band(Style::new(), sel, th)),
        Span::styled(num, band(Style::new().fg(th.meta), sel, th)),
        Span::styled(" ", band(Style::new(), sel, th)),
        Span::styled(
            gl,
            band(
                Style::new()
                    .fg(gl_c)
                    .add_modifier(if urgent(p) { Modifier::BOLD } else { Modifier::empty() }),
                sel,
                th,
            ),
        ),
        Span::styled(rv, band(Style::new().fg(rv_c), sel, th)),
        Span::styled(" ", band(Style::new(), sel, th)),
        Span::styled(
            format!("{:>ww$} ", g.trunc(window(p), ww)),
            band(Style::new().fg(th.label), sel, th),
        ),
        Span::styled(pad(label, name_w + 1), band(Style::new().fg(name_c).add_modifier(dim), sel, th)),
        Span::styled(pad(msg, msg_w), band(Style::new().fg(text_c).add_modifier(dim), sel, th)),
    ];
    spans.extend(extra.into_iter().map(|s| {
        let st = band(s.style, sel, th);
        s.style(st)
    }));
    spans.push(Span::styled(
        format!(" {:>RAIL_W$}", g.trunc(&age, RAIL_W)),
        band(Style::new().fg(rail_c), sel, th),
    ));
    spans.push(Span::styled(
        if active { pane_mark(g) } else { " " },
        band(Style::new().fg(th.accent), sel, th),
    ));
    Line::from(spans)
}

/// A subagent's type column: its `agentType`, else what kind it is.
fn sub_type(s: &Sub) -> &str {
    match (s.ty.is_empty(), s.kind) {
        (false, _) => &s.ty,
        (true, SubKind::Fork) => "fork",
        (true, SubKind::Teammate) => "teammate",
        (true, SubKind::Subagent) => "agent",
    }
}

/// A subagent's age off its start, as the rail prints it; empty before its first row.
/// An ended agent's (#301) running or idle subagent has none: nothing runs to age.
fn age_of(p: &Pane, s: &Sub, now: u64) -> String {
    // exhaustive, as sub_glyph is: a new state fails to compile until it is aged (#399)
    let from = match s.state {
        SubState::Running | SubState::Idle if p.ended => return String::new(),
        // an idle teammate ages from its last sign of life
        SubState::Idle => s.active_at.or(s.started),
        // #454: a teammate woken again runs since its newest start, not its first
        SubState::Running => s.started.max(s.resumed_at),
        SubState::Failed | SubState::Done | SubState::Stopped => s.started,
        // an end nobody recorded (#361) is a quiet row, never a line: quiet_age ages it
        SubState::EndUnknown => s.active_at.or(s.started),
    };
    from.map(|t| fmt_dur(now.saturating_sub(t))).unwrap_or_default()
}

/// The `◌ N quiet` line's age: its newest sign of life.
fn quiet_age(p: &Pane, now: u64) -> String {
    let quiet = |st: SubState| match st {
        SubState::EndUnknown => true,
        SubState::Running | SubState::Idle | SubState::Failed | SubState::Done | SubState::Stopped => false,
    };
    let q = p.subs.iter().filter(|s| quiet(s.state));
    q.filter_map(|s| s.active_at.or(s.started))
        .max()
        .map(|t| fmt_dur(now.saturating_sub(t)))
        .unwrap_or_default()
}

/// A token count in at most six cells: `842`, `12.4k`, `9k`, `3.1M`.
pub fn fmt_tokens(n: u64) -> String {
    let one = |v: f64, unit: &str| {
        let s = format!("{v:.1}");
        format!("{}{unit}", s.strip_suffix(".0").unwrap_or(&s))
    };
    match n {
        0..1000 => n.to_string(),
        1000..999_950 => one(n as f64 / 1e3, "k"),
        _ => one(n as f64 / 1e6, "M"),
    }
}

/// The type column's widest, a description's narrowest before the type gives
/// way, and the narrowest the type gets while there is any description.
const TYPE_MAX: usize = 16;
const DESC_MIN: usize = 12;
const DESC_SHORT: usize = 8;
const TYPE_MIN: usize = 6;
/// ` 12.4k`: the token column, a space and six cells.
const TOK_W: usize = 7;

/// The tree's columns in `avail` cells for a type column `tcol` wide:
/// `(type, description, tokens shown)`. Tokens go first, then the description
/// narrows to [`DESC_SHORT`], then the type to [`TYPE_MIN`], then the
/// description goes; the age is the rail's and stays.
fn tree_cols(avail: usize, tcol: usize) -> (usize, usize, bool) {
    let tcol = tcol.min(avail);
    if avail >= tcol + 1 + DESC_MIN + TOK_W {
        return (tcol, avail - tcol - 1 - TOK_W, true);
    }
    if avail >= tcol + 1 + DESC_SHORT {
        return (tcol, avail - tcol - 1, false);
    }
    let tcol = TYPE_MIN.max(avail.saturating_sub(1 + DESC_SHORT)).min(avail).min(tcol);
    (tcol, avail.saturating_sub(tcol + 1), false)
}

/// One tree line (#313) under its agent, `last` its tree's last: `├ ● Explore
/// find auth callers  12.4k  2m12s`, the rail and the mark column where the
/// agent row has them. `tcol` is the type column the tree's lines share.
fn tree_row(ps: &[Pane], row: &Row, last: bool, tcol: usize, w: usize, now: u64, th: &Theme) -> Line<'static> {
    let g = &th.g;
    let branch = match (g.ascii, last) {
        (false, false) => "     ├ ",
        (false, true) => "     └ ",
        (true, false) => "    |- ",
        (true, true) => "    `- ",
    };
    let mut spans = vec![Span::styled(branch, Style::new().fg(th.faint))];
    // `     ├ ● ` + text + ` ` + rail + the mark column
    let avail = w.saturating_sub(9 + 1 + RAIL_W + 1);
    let (text, age) = match *row {
        Row::Done(i, n, stopped) => {
            // a stop is the user's (#336), not a finish: named apart when there is one,
            // and alone, with the stopped mark, when nothing finished on its own (#399)
            let (gl, c) = if n == stopped {
                sub_glyph(th, &ps[i], SubState::Stopped)
            } else {
                (g.done, th.done)
            };
            spans.push(Span::styled(gl, Style::new().fg(c)));
            let label = match stopped {
                0 => format!(" {n} done"),
                m if m == n => format!(" {m} stopped"),
                // the done count leaves the stops out: they are named on their own
                m => format!(" {} done {} {m} stopped", n - m, g.dot),
            };
            (
                vec![Span::styled(pad(g.trunc(&label, avail + 1), avail + 1), Style::new().fg(th.value))],
                String::new(),
            )
        }
        Row::Quiet(i, n) => {
            // EndUnknown's mark, from the one table
            let (gl, c) = sub_glyph(th, &ps[i], SubState::EndUnknown);
            spans.push(Span::styled(gl, Style::new().fg(c)));
            (
                vec![Span::styled(
                    pad(g.trunc(&format!(" {n} quiet"), avail + 1), avail + 1),
                    Style::new().fg(th.value),
                )],
                quiet_age(&ps[i], now),
            )
        }
        Row::More(_, n) => (
            vec![Span::styled(
                pad(g.trunc(&format!("+{n} more"), avail + 2), avail + 2),
                Style::new().fg(th.meta),
            )],
            String::new(),
        ),
        Row::Sub(i, j) => {
            let s = &ps[i].subs[j];
            let (gl, c) = sub_glyph(th, &ps[i], s.state);
            // a user's stop (#336) dims, as an ended agent's tree does
            let stopped = match s.state {
                SubState::Stopped => true,
                SubState::Running | SubState::Idle | SubState::Failed | SubState::Done | SubState::EndUnknown => false,
            };
            let dim = if ps[i].ended || stopped { Modifier::DIM } else { Modifier::empty() };
            spans.push(Span::styled(gl, Style::new().fg(c).add_modifier(dim)));
            let (tw, dw, tok) = tree_cols(avail, tcol);
            let mut t = vec![Span::styled(
                format!(" {}", pad(g.trunc(sub_type(s), tw), tw)),
                Style::new().fg(th.label),
            )];
            if dw > 0 {
                t.push(Span::styled(
                    format!(" {}", pad(g.trunc(&s.desc, dw), dw)),
                    Style::new().fg(th.value),
                ));
            }
            if tok {
                let n = if s.tokens > 0 { fmt_tokens(s.tokens) } else { String::new() };
                t.push(Span::styled(format!(" {:>6}", g.trunc(&n, 6)), Style::new().fg(th.meta)));
            }
            (
                t.into_iter().map(|sp| sp.patch_style(Style::new().add_modifier(dim))).collect(),
                age_of(&ps[i], s, now),
            )
        }
        Row::Needs | Row::Head(_) | Row::Agent(_) => return Line::default(),
    };
    spans.extend(text);
    spans.push(Span::styled(
        format!(" {:>RAIL_W$} ", g.trunc(&age, RAIL_W)),
        Style::new().fg(th.meta),
    ));
    Line::from(spans)
}

/// One header (6.1, 6.2): `▾ api ──── ▲1 ●2 ✓1`, folded `▸ web ── 3 folded · ▲1 ●1`.
fn head_row(name: &str, members: &[usize], ps: &[Pane], folded: bool, sel: bool, w: usize, th: &Theme) -> Line<'static> {
    let g = &th.g;
    let mut counts: Vec<Span> = vec![];
    let live = [State::NeedsInput, State::Error, State::Running, State::Done, State::Unknown].map(Some);
    // #301: ended agents count under their own glyph, last
    for st in live.into_iter().chain([None]) {
        let n = members
            .iter()
            .filter(|&&i| st.map_or(ps[i].ended, |s| !ps[i].ended && ps[i].state == s))
            .count();
        if n > 0 {
            let (gl, c) = st.map_or((g.ended, th.meta), |s| th.glyph(s));
            counts.push(Span::styled(format!(" {gl}"), band(Style::new().fg(c), sel, th)));
            counts.push(Span::styled(n.to_string(), band(Style::new().fg(th.value), sel, th)));
        }
    }
    if folded {
        let hid = members.iter().filter(|&&i| !ps[i].raised && !urgent(&ps[i])).count();
        let lead = if hid > 0 {
            format!(" {hid} folded {}", g.dot)
        } else {
            format!(" folded {}", g.dot)
        };
        counts.insert(0, Span::styled(lead, band(Style::new().fg(th.value), sel, th)));
    }
    let counts_w: usize = counts.iter().map(|s| s.content.width()).sum::<usize>() + 2;
    // `▎ ▾ ` + name + ` ` + rule + counts + ` ` + the active column
    let name = g.trunc_middle(name, w.saturating_sub(4 + 1 + 3 + counts_w).max(1));
    let rule = w.saturating_sub(4 + name.width() + 1 + counts_w);
    let mut spans = vec![
        Span::styled(if sel { g.active } else { " " }, Style::new().fg(th.accent)),
        Span::styled(format!(" {} ", fold_mark(g, folded)), band(Style::new().fg(th.label), sel, th)),
        Span::styled(
            format!("{name} "),
            band(Style::new().fg(th.value).add_modifier(Modifier::BOLD), sel, th),
        ),
        Span::styled(g.plain.horizontal_top.repeat(rule), band(Style::new().fg(th.faint), sel, th)),
    ];
    spans.extend(counts);
    spans.push(Span::styled("  ", band(Style::new(), sel, th)));
    Line::from(spans)
}

/// #3281: the header over who needs you, whatever the session: the words and the rule, nothing to fold.
fn needs_row(w: usize, th: &Theme) -> Line<'static> {
    const SAY: &str = "Needs you";
    let rule = w.saturating_sub(2 + SAY.width() + 1 + 2);
    Line::from(vec![
        Span::raw("  "),
        Span::styled(SAY, Style::new().fg(th.value).add_modifier(Modifier::BOLD)),
        Span::styled(format!(" {}", th.g.plain.horizontal_top.repeat(rule)), Style::new().fg(th.faint)),
    ])
}

fn list_board(f: &mut Frame, area: Rect, v: &View, nav: &Nav) -> Drawn {
    let th = v.th;
    let room = nav.fit(list_room(area)).max(1);
    let rows = nav.rows_in(v.panes, room);
    let r = nav.find(&rows, v.panes);
    // the same clamp Nav applies; a resize can land between a key and a draw
    let top = view_top(&rows, nav.top, r, room);
    let last = rows.len().min(top + room);
    // which agent has the keys, of those the filter keeps
    let kept: Vec<usize> = (0..v.panes.len()).filter(|&i| find_match(&v.panes[i], &nav.filter)).collect();
    let at = rows.get(r).and_then(|row| match row {
        Row::Agent(i) => kept.iter().position(|k| k == i),
        _ => None,
    });
    let count = match at {
        Some(k) => format!("{} of {}", k + 1, kept.len()),
        None if kept.is_empty() => format!("0 of {}", v.panes.len()),
        None => String::new(),
    };
    let hints = if nav.field {
        // the field has the keys, so its keys are the bar (D19)
        find_hints(&th.g, !rows.is_empty())
    } else if rows.is_empty() && nav.filtering() {
        chrome::pairs(&[("/", "edit"), ("?", "keys"), ("esc", "clear filter")])
    } else {
        keys_on(v, nav.focus(v.panes), nav.pane(v.panes))
    };
    let mut drawn = frame(f, area, v, hints, count);
    let body = rows_of(area);
    // D1: at 96 columns and over the selection's pane takes the right of the body
    let (mut inner, side) = match list_w(area.width) {
        Some(lw) => {
            let [l, r] = Layout::horizontal([Constraint::Length(lw), Constraint::Min(0)]).areas(body);
            (l, Some(r))
        }
        None => (body, None),
    };
    if nav.field && inner.height >= 2 {
        let [field, _, rest] = Layout::vertical([Constraint::Length(1), Constraint::Length(1), Constraint::Min(0)]).areas(inner);
        f.render_widget(find_field(th, &nav.filter, field.width as usize), field);
        inner = rest;
    }

    if rows.is_empty() && nav.filtering() {
        f.render_widget(Paragraph::new(no_match(th, nav, inner.width as usize)), inner);
    } else {
        let w = inner.width as usize;
        let ww = win_w(v.panes);
        let lw = label_w(v.panes, &th.g);
        let mut digit = 0;
        let lines: Vec<Line> = rows[top..last]
            .iter()
            .enumerate()
            .map(|(k, row)| {
                let sel = top + k == r;
                match row {
                    Row::Needs => needs_row(w, th),
                    Row::Head(s) => {
                        // all of the session's, those that stand on top too
                        let members: Vec<usize> = (0..v.panes.len()).filter(|&i| session(&v.panes[i]) == s).collect();
                        // folded only where the fold applies: the open field shows every group
                        let shut = nav.folds.contains(s) && !(nav.field && nav.filtering());
                        head_row(s, &members, v.panes, shut, sel, w, th)
                    }
                    Row::Agent(i) => {
                        // the first nine agent rows on screen carry a digit (D6)
                        digit += 1;
                        let num = (digit <= 9).then_some(digit);
                        let p = &v.panes[*i];
                        agent_row(p, num, sel, p.id == v.active, ww, lw, w, &nav.seen, th)
                    }
                    Row::Sub(i, _) | Row::Done(i, ..) | Row::Quiet(i, _) | Row::More(i, _) => {
                        let last = !rows.get(top + k + 1).is_some_and(Row::tree);
                        // the type column: the widest type among the tree's lines
                        let tcol = rows
                            .iter()
                            .filter_map(|r| match r {
                                Row::Sub(a, j) if a == i => Some(sub_type(&v.panes[*a].subs[*j]).width()),
                                _ => None,
                            })
                            .max()
                            .unwrap_or(0)
                            .min(TYPE_MAX);
                        tree_row(v.panes, row, last, tcol, w, nav.seen.now, th)
                    }
                }
            })
            .collect();
        f.render_widget(Paragraph::new(lines), inner);
        // with tmux lost its words stand over the last rows, and no agent can be reached
        for (at, k) in inner.rows().zip(top..last).filter(|_| !v.lost) {
            drawn.add(at, Hit::Row(k));
        }
    }
    if let Some(side) = side {
        let i = match rows.get(r) {
            Some(Row::Agent(i)) => Some(*i),
            _ => None,
        };
        side_pane(f, side, v, i);
    }
    drawn
}

// ------------------------------------------------ the right pane (D1, #284)

/// D1: from this board width the list shares the body with the selection's pane.
pub const SPLIT_W: u16 = 96;

/// The list's width when the board splits, `clamp(w/3 + 8, 40, 64)`: 41 at 100
/// and 64 at 180, which leaves the pane 116. `None` below [`SPLIT_W`], where the
/// list takes the whole width.
pub fn list_w(w: u16) -> Option<u16> {
    (w >= SPLIT_W).then(|| (w / 3 + 8).clamp(40, 64))
}

/// The pane's rows above the screen: its name, where, asked, said, doing, a blank, the rule.
const PANE_HEAD: u16 = 7;

/// The screen rows the pane shows on a board of `area`, which is what the worker
/// captures.
pub fn pane_rows(area: Rect) -> usize {
    list_room(area).saturating_sub(usize::from(PANE_HEAD))
}

/// The mark on a screen line cut at the pane's edge, one cell in both tiers:
/// the ellipsis is three in ascii, and a pane line may end in `…` of its own.
const CLIP_MARK: (&str, &str) = ("›", ">");

/// The selection's pane, behind one line: its name as the list has it, its state and age;
/// where it runs, what was asked, said, and is being done; then its screen, the
/// newest line on the last row. `i` indexes the panes; `None` is no agent selected.
fn side_pane(f: &mut Frame, area: Rect, v: &View, i: Option<usize>) {
    let th = v.th;
    let g = &th.g;
    let block = Block::new()
        .borders(Borders::LEFT)
        .border_set(g.plain)
        .border_style(Style::new().fg(th.faint))
        .padding(Padding::left(1));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let w = inner.width as usize;
    let Some(i) = i else {
        let say = g.trunc("The agent you pick shows here.", w);
        f.render_widget(Line::styled(say, Style::new().fg(th.meta)), inner);
        return;
    };
    let p = &v.panes[i];
    let urgent_c = if needs(p) {
        Some(th.needs)
    } else if p.state == State::Error && !p.ended {
        Some(th.error)
    } else {
        None
    };
    let word = if needs(p) { "needs you" } else { pane_word(p) };
    // the list row's age rule: idle has none worth reading
    let right = match (p.state, p.since) {
        (State::Unknown, _) | (_, None) => format!(" {word}"),
        (_, Some(s)) => format!(" {word} {} {}", g.dot, fmt_dur(s)),
    };
    let (gl, gl_c) = glyph(th, p);
    let (rv, rv_c) = th.review_mark(&p.review);
    let room = w.saturating_sub(right.width() + gl.width() + rv.width() + 1);
    let wher = format!("{} {} ", crate::pick::clean(&p.wher), g.dot);
    let name = g.trunc_middle(&format!("{wher}{}", shown_label(p, g, room.saturating_sub(wher.width())).0), room);
    let name_st = Style::new()
        .fg(if dimmed(p) { th.meta } else { th.value })
        .add_modifier(Modifier::BOLD);
    let title = Line::from(vec![
        Span::styled(gl, Style::new().fg(gl_c)),
        Span::styled(rv, Style::new().fg(rv_c)),
        Span::raw(" "),
        Span::styled(name, name_st),
    ]);
    let head_h = PANE_HEAD.min(inner.height);
    let [hd, body] = Layout::vertical([Constraint::Length(head_h), Constraint::Min(0)]).areas(inner);
    let pv = v.pvs.get(i).map(|o| o.as_deref());
    let (screen, shot) = screen_lines(pv, body.height as usize, w, th);
    let mut head = vec![title, where_line(p, w, th)];
    head.extend(said_lines(p, w, th));
    head.push(Line::default());
    head.push(rule(&shot, w, th));
    f.render_widget(Paragraph::new(head), hd);
    let right = Line::styled(right, Style::new().fg(urgent_c.unwrap_or(th.meta)));
    f.render_widget(right.right_aligned(), Rect { height: 1, ..hd });
    let mut para = Paragraph::new(screen);
    if dimmed(p) {
        // as the tile's: a terminal that ignores DIM still has the meta title
        para = para.style(Style::new().add_modifier(Modifier::DIM));
    }
    f.render_widget(para, body);
}

/// `/src/api · ⑂feat/rate-limit   ◆ review pending`: the work dir gives way first, cut
/// in its middle, then goes, so the branch stays. No pane id: the info screen's first
/// row and the log keep it (#1409).
fn where_line(p: &Pane, w: usize, th: &Theme) -> Line<'static> {
    let g = &th.g;
    let (rv, rv_c) = th.review_mark(&p.review);
    let review = match p.review.as_str() {
        "pending" => format!("{rv} review pending"),
        "sent" | "pasted" => format!("{rv} review sent"),
        _ => String::new(),
    };
    let sep = format!(" {} ", g.dot);
    let br = facts::branch(&p.loc);
    let tail = if br.is_empty() {
        String::new()
    } else {
        format!("{}{}", branch_mark(g, br), g.trunc_middle(br, 32))
    };
    let gap = if review.is_empty() { 0 } else { 3 + review.width() };
    let room = w.saturating_sub(gap);
    // the branch and the separator before it, when there is a branch
    let path_w = room.saturating_sub(if tail.is_empty() { 0 } else { tail.width() + sep.width() });
    // #452: the dir the branch came from; `path` only where no fetch set one
    let dir = if p.dir.is_empty() { &p.path } else { &p.dir };
    let text = if dir.is_empty() || path_w < 8 {
        g.trunc(&tail, room)
    } else if tail.is_empty() {
        g.trunc_middle(dir, path_w)
    } else {
        format!("{}{sep}{tail}", g.trunc_middle(dir, path_w))
    };
    let mut spans = vec![Span::styled(text, Style::new().fg(th.meta))];
    if !review.is_empty() && w >= gap {
        spans.push(Span::raw("   "));
        spans.push(Span::styled(review, Style::new().fg(rv_c)));
    }
    Line::from(spans)
}

/// The `asked`, `said` and `doing` rows: the info screen's three. A blocked
/// agent's third row is its question, an erring one's its error, and an ended
/// agent's says `ended`.
fn said_lines(p: &Pane, w: usize, th: &Theme) -> Vec<Line<'static>> {
    let g = &th.g;
    let tw = w.saturating_sub(7);
    let urgent = !p.msg.is_empty() && urgent(p);
    let (label, text, c) = match p.state {
        _ if p.ended => ("doing", ENDED.to_string(), th.meta),
        State::Unknown if p.other => ("doing", g.trunc(NO_STATE, tw), th.meta),
        State::NeedsInput if urgent => ("needs", g.trunc(&p.msg, tw), th.needs),
        State::Error if urgent => ("error", g.trunc(&p.msg, tw), th.error),
        _ if p.doing.is_empty() => ("doing", String::new(), th.value),
        _ => ("doing", g.trunc(&p.does(), tw), th.value),
    };
    let row = |label: &str, text: String, c| {
        // never the word "unknown": nothing there reads as a dash
        let (text, c) = if text.is_empty() {
            (g.trunc(g.dash, tw), th.meta)
        } else {
            (text, c)
        };
        Line::from(vec![
            Span::styled(format!("{label:<7}"), Style::new().fg(th.label)),
            Span::styled(text, Style::new().fg(c)),
        ])
    };
    vec![
        row("asked", g.trunc(&p.asked, tw), th.value),
        row("said", g.trunc(&p.said, tw), th.quote),
        row(label, text, c),
    ]
}

/// What the screen part shows, for the rule over it.
enum Shot {
    /// no capture has come back yet
    Unread,
    Failed,
    Blank,
    Lines(usize),
}

/// `── live · 17 lines ───`, in the faint role but for its words.
fn rule(s: &Shot, w: usize, th: &Theme) -> Line<'static> {
    let g = &th.g;
    let words = match s {
        Shot::Unread | Shot::Failed => "live".to_string(),
        Shot::Blank => format!("live {} blank", g.dot),
        Shot::Lines(1) => format!("live {} 1 line", g.dot),
        Shot::Lines(n) => format!("live {} {n} lines", g.dot),
    };
    let bar = g.plain.horizontal_top;
    let words = g.trunc(&words, w.saturating_sub(4));
    let rest = w.saturating_sub(3 + words.width() + 1);
    Line::from(vec![
        Span::styled(format!("{bar}{bar} "), Style::new().fg(th.faint)),
        Span::styled(words, Style::new().fg(th.meta)),
        Span::styled(format!(" {}", bar.repeat(rest)), Style::new().fg(th.faint)),
    ])
}

/// The screen in `h` rows of `w` cells: ANSI kept, never wrapped, drawn from the
/// top, and a line cut at the edge ends in [`CLIP_MARK`]. The worker has chosen
/// the view already (`data::view`), whose last row is its anchor, so a view
/// taller than `h` (the terminal shrank since) keeps its last rows. `pv` is as
/// `View::pvs` holds it.
fn screen_lines(pv: Option<Option<&str>>, h: usize, w: usize, th: &Theme) -> (Vec<Line<'static>>, Shot) {
    let say = |t: &str, c| vec![Line::from(Span::styled(th.g.trunc(t, w), Style::new().fg(c)))];
    let text = match pv {
        None => return (say("reading the screen \u{2026}", th.meta), Shot::Unread),
        // a failed capture is a gone pane, never a quiet one (the tiles' rule)
        Some(None) => return (say("capture failed", th.error), Shot::Failed),
        Some(Some(t)) => t,
    };
    let lines: Vec<Line<'static>> = text.as_bytes().into_text().unwrap_or_default().lines.iter().map(lay).collect();
    if lines.iter().all(|l| cols(l) == trailing_blanks(l)) {
        return (vec![], Shot::Blank);
    }
    let n = lines.len().min(h);
    let mark = Span::styled(if th.g.ascii { CLIP_MARK.1 } else { CLIP_MARK.0 }, Style::new().fg(th.meta));
    let out = lines[lines.len() - n..].iter().map(|l| clip(l, w, &mark)).collect();
    (out, Shot::Lines(n))
}

/// A line as the terminal lays it out: a tab pads to the next stop of 8, and a
/// grapheme holding any other control takes no cell, as ratatui drops it.
fn lay(l: &Line<'static>) -> Line<'static> {
    let mut col = 0;
    let spans: Vec<Span<'static>> = l
        .spans
        .iter()
        .map(|sp| {
            let mut t = String::new();
            for g in sp.content.graphemes(true) {
                if g == "\t" {
                    let n = 8 - col % 8;
                    t.extend(std::iter::repeat_n(' ', n));
                    col += n;
                } else if !g.contains(char::is_control) {
                    t.push_str(g);
                    col += g.width();
                }
            }
            Span::styled(t, sp.style)
        })
        .collect();
    Line::from(spans).style(l.style)
}

/// The cells a laid line takes, per grapheme as ratatui draws it: a char's own
/// width is 0 for a VS16 that widens its emoji.
fn cols(l: &Line) -> usize {
    l.spans.iter().flat_map(|s| s.content.graphemes(true)).map(|g| g.width()).sum()
}

/// A laid line `l` in `w` cells, or cut to `w - 1` and marked. Trailing blanks
/// do not count: a TUI pads its lines to its own width, which is not a cut.
fn clip(l: &Line<'static>, w: usize, mark: &Span<'static>) -> Line<'static> {
    if cols(l).saturating_sub(trailing_blanks(l)) <= w {
        return l.clone();
    }
    let room = w.saturating_sub(mark.width());
    let (mut used, mut spans) = (0, vec![]);
    'cut: for sp in &l.spans {
        let mut kept = String::new();
        for g in sp.content.graphemes(true) {
            if used + g.width() > room {
                spans.push(Span::styled(kept, sp.style));
                break 'cut;
            }
            used += g.width();
            kept.push_str(g);
        }
        spans.push(Span::styled(kept, sp.style));
    }
    // a wide glyph that would straddle the cut leaves a cell: pad it, so the
    // mark sits on the last column
    spans.push(Span::raw(" ".repeat(room.saturating_sub(used))));
    spans.push(mark.clone());
    Line::from(spans).style(l.style)
}

/// The blank cells at the end of a laid line.
fn trailing_blanks(l: &Line) -> usize {
    let mut n = 0;
    for sp in l.spans.iter().rev() {
        let t = sp.content.trim_end_matches(' ');
        n += sp.content.len() - t.len();
        if !t.is_empty() {
            break;
        }
    }
    n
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

/// A return-trip note that reports success stays this long (D9).
pub const NOTE_TTL: Duration = Duration::from_secs(5);
/// D8's note on `a`, unchanged by D20.
const SHORT_NOTE: Duration = Duration::from_secs(2);

/// A footer note. `ttl: None` stays until a key. `failed`: a failure or a refusal, which
/// [`note_line`] draws as one.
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

/// A hook problem, `why`'s line, goes on the footer as a failure, `hooks:` and the line, until a key,
/// once per run and never over another note; `why` is asked only while it may go. The board has two,
/// each with its own `told`: the first hook folder the store refuses
/// ([`crate::hook::refused_dir`], #1921) and the first hook log or `.live` (#1954), `subagents/`
/// folder or meta file (#1984) or transcript (#2026) a fetch could not read, or `@cockpit_subs`
/// that is not a count (#2029) ([`Snapshot::unread`]). `told`: whether it went. Whether it went
/// now.
pub fn note_hooks(note: &mut Option<Note>, told: &mut bool, why: impl FnOnce() -> Option<String>, now: Instant) -> bool {
    if *told || note.is_some() {
        return false;
    }
    let Some(why) = why() else {
        return false;
    };
    *told = true;
    *note = Some(Note::failed(format!("hooks: {why}"), now));
    true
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
/// `▲`, else the client's pane, else the first row.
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

/// What `board.state` version 1 keeps, each line optional: the selection, then
/// one `fold <session>` line per folded session, then the kept find filter (D7).
/// A change to this layout bumps `STATE_HEAD`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Saved {
    pub sel: Option<String>,
    pub folds: BTreeSet<String>,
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
    for f in &s.folds {
        b.push_str(&format!("fold {f}\n"));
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
            Some(("sel", p)) if s.sel.is_none() && s.folds.is_empty() && s.filter.is_none() && is_pane_id(p) => s.sel = Some(p.to_string()),
            Some(("fold", n)) if s.filter.is_none() && fold_name(n) && s.folds.insert(n.to_string()) => {}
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

/// Created new beside it with `O_NOFOLLOW`, mode 0600, then renamed over it:
/// a rename replaces a symlink rather than following it.
pub fn write_state(path: &std::path::Path, s: &Saved) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    if let Some(d) = path.parent() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(d)?;
    }
    let tmp = path.with_extension(format!("state.{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(0o600)
        .open(&tmp)?;
    let r = f.write_all(state_text(s).as_bytes()).and_then(|_| std::fs::rename(&tmp, path));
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

/// The folds a save keeps: a fold outlives its tmux session only until the
/// next save, but not a moment with no agent in a session that is still there.
pub fn kept_folds(folds: &BTreeSet<String>, sessions: &BTreeSet<String>) -> BTreeSet<String> {
    folds.intersection(sessions).cloned().collect()
}

/// The tile a pane id sits on, `0` when it is gone.
fn tile_of(ps: &[Pane], id: &str) -> usize {
    ps.iter().position(|p| p.id == id).unwrap_or(0)
}

/// The list selection as a pane id: a header gives its first agent, which is
/// what `sel %N` can hold. `ps` is never empty here.
fn sel_id(ps: &[Pane], nav: &Nav) -> String {
    if let Some(p) = nav.pane(ps) {
        return p.id.clone();
    }
    let first = match &nav.sel {
        Sel::Head(s) => ps.iter().find(|p| session(p) == s),
        // a filter that matches nothing shows no row: the pane is still the selection
        Sel::Pane(id) => ps.iter().find(|p| p.id == *id),
    };
    first.unwrap_or(&ps[0]).id.clone()
}

// #228: the one place `i` opens a view. `None` keeps the board open: the info
// screen is drawn in-process, over the selected tile (#252).
fn info(_id: &str) -> Option<String> {
    None
}

// ------------------------------------------------ extra actions and the confirm (D8, D18)

/// One board action beyond the key table: a key on an agent that exits with
/// `<verb> %N` for the wrapper to run. On a list header only where [`Extra::head`] is set.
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
    /// what `expect` holds, for the note when it is empty
    pub checks: &'static str,
    /// whether the agent is offered the key at all: the footer lists it, and
    /// the key acts, only where this holds (#301)
    pub offered: fn(&Pane) -> bool,
    /// the note when the key is pressed where it is not offered
    pub not_here: &'static str,
    /// #2671: the key on a list header, given the session, its panes in list order and the pane
    /// the board was opened from: the question for all of them, with the panes a yes acts on
    /// ([`ConfirmAsk::targets`]), or the note of a refusal. The board runs it off the key loop
    /// ([`read_on_thread`]). `None` for a key that acts on one agent only.
    pub head: Option<HeadRead>,
}

/// [`Extra::expect`]'s read of an agent: the value, or why it cannot be read.
pub type ExpectRead = fn(&Pane) -> Result<String, String>;

/// #2671: [`Extra::head`]'s read: the session, its panes in list order and the opener's pane id,
/// to the header's question and the panes a yes acts on.
pub type HeadRead = fn(&str, Vec<Pane>, &str) -> Asked;

// #228: the board's extra actions. A key here must not clash with KEYS, D6's
// keys, D7's `/` or D8's `a`; the wrapper's arms live under `# #228 verbs` in
// scripts/cockpit-board, which ends the loop on a verb it does not know.
pub static EXTRAS: &[Extra] = &[
    Extra {
        key: 'x',
        label: "kill",
        help: "kill its pane, after a confirm; on an ended agent, close the pane",
        verb: "kill",
        // #301: the pane dies, never the window, so the question names the pane, by its label (#1407)
        confirm: kill_ask,
        // `%N @W`: ids, never the name, as agent windows tend to share one
        // (`claude`). The pane must still be in the window the person saw; and
        // a wrapper from before #301, which kills the window, reads no `@W` here
        // and refuses rather than kill more than was asked.
        expect: Some(|p| {
            Ok(if is_window_id(&p.win) && is_pane_id(&p.id) {
                format!("{} {}", p.id, p.win)
            } else {
                String::new()
            })
        }),
        checks: "window id",
        offered: |_| true,
        not_here: "",
        reads: Some("what runs in the pane"),
        head: None,
    },
    Extra {
        key: 'o',
        label: "resume",
        help: "on an ended agent: claude --resume its session in a new pane",
        verb: "resume",
        confirm: resume_ask,
        // the session the row showed; the wrapper resumes only if the pane holds it still
        expect: Some(|p| Ok(p.sess.clone())),
        checks: "session id",
        offered: resumable,
        not_here: "resume is for an ended agent with a session id",
        reads: Some("its last claude"),
        head: None,
    },
    Extra {
        key: 'm',
        label: "switch",
        help: "move its claude to the next open account, through the account mod or a restart",
        verb: "switch",
        confirm: switch_ask,
        // the account the tile showed and the claude that ran: `accounts switch --seen` leaves a
        // pane that has moved off the account since, as after a switch tmux answered late (#2695),
        // or runs another claude, which the question was not about (#2986). No account, no value.
        expect: Some(|p| match &p.account {
            Some(a) => Ok(format!("{a}:{}", crate::data::claude_id(p))),
            None => Ok(String::new()),
        }),
        checks: "account",
        offered: switchable,
        not_here: "switch needs a claude with no turn or background work running",
        reads: Some("the accounts"),
        head: None,
    },
    Extra {
        key: 'R',
        label: "restart",
        help: "restart and resume its claude, after a confirm; on a header, every idle claude there",
        verb: "restart",
        confirm: restart_ask,
        // #2671: the claude the row showed ([`data::claude_id`](crate::data::claude_id)): `resume restart
        // --seen` leaves a pane that runs another claude since
        expect: Some(|p| Ok(crate::data::claude_id(p))),
        checks: "claude",
        offered: restartable,
        not_here: "restart needs a claude with a session and no turn or background work running",
        reads: Some("the accounts"),
        head: Some(header_restart_ask),
    },
];

/// #2978: `x`'s question: the pane by its label (#1407), and [`kill_words`].
fn kill_ask(p: &Pane) -> Result<Option<ConfirmAsk>, String> {
    let text = format!("kill pane {}{}", p.full_label().spelled("·"), kill_words(&p.id, &p.cmd).1);
    Ok(Some(ConfirmAsk {
        text,
        yes: None,
        targets: None,
    }))
}

/// What a kill's question says when the agents it ends cannot be told.
pub const CANNOT_TELL: &str = "it may hold other agents, cockpit cannot tell";

/// The end of a question that kills pane `id`, whose program is `cmd`, the question mark included:
/// each agent that the kill ends besides the program in front ([`behind`](crate::data::behind)).
/// Where that cannot be told it says so, and a yes still kills: the person chose the pane. Before it,
/// the agent in front, for a question that does not name it as the board's label does.
pub fn kill_words(id: &str, cmd: &str) -> (Option<String>, String) {
    // the pane's process now
    let pid = crate::data::tmux(&["display-message", "-p", "-t", id, crate::data::PANE_PID]);
    let found = match pid.as_deref().map(str::trim) {
        Some(pid) if !pid.is_empty() => crate::data::behind(pid, crate::data::agentish(cmd), &mut None),
        _ => Err("tmux did not answer the read of the pane"),
    };
    let Ok(b) = found else {
        return (None, format!("? {CANNOT_TELL}"));
    };
    let words = match &b.others[..] {
        [] => "?".into(),
        [(name, false)] => format!(", and {name}, in the background?"),
        [(name, true)] if b.front.is_some() => format!(", and {name}, stopped behind it?"),
        [(name, true)] => format!(", and {name}, stopped in its shell?"),
        more => {
            let names: Vec<&str> = more.iter().map(|(n, _)| n.as_str()).collect();
            let what = if b.front.is_some() {
                "more agents behind it"
            } else {
                "agents in its shell"
            };
            format!(", and {} {what}: {}?", more.len(), names.join(", "))
        }
    };
    (b.front, words)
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
    let trace = read.map_err(|why| format!("not resumed: {}: {why}", p.wher))?;
    let why = trace.as_deref().and_then(crate::data::ran_apart);
    Ok(why.map(|why| ConfirmAsk {
        text: format!("{why}. The new Claude would run outside one, with your full access. Resume anyway?"),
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
    let found = crate::data::accounts::read().map_err(|why| format!("not switched: {}: {why}", p.wher))?;
    let (own, _, _) = crate::data::agent_at(&p.id, &found.accounts)
        .ok_or_else(|| format!("not switched: {}: {} is gone or runs no agent", p.wher, p.id))?;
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
        text,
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
/// never of the board's, whose may not be read yet (#2876).
/// The rest `resume restart` refuses (its session in another pane, the account, the start folder,
/// the transcript) comes back after `y` as its own line.
pub fn restart_ask(p: &Pane) -> Result<Option<ConfirmAsk>, String> {
    let (ask, _) = restart_read_ask(p).map_err(|r| format!("not restarted: {}: {}", p.wher, r.why()))?;
    Ok(Some(ask))
}

/// #2671: `R`'s read of `p` at the key press, for a row and a header alike: its question
/// ([`ask_before_resume`]) and the draft mark it read, or why no yes would restart it.
fn restart_read_ask(p: &Pane) -> Result<(ConfirmAsk, Draft), Refusal> {
    let (own, changes) = resume_changes(&p.id)?;
    let draft = crate::fleet::draft_now(&p.id);
    Ok((ask_before_resume(&own, draft, changes), draft))
}

/// #2671: why `R` refuses a pane at the key press, by the kind a header counts it as.
#[derive(Clone, Debug, PartialEq)]
enum Refusal {
    /// the pane, its tmux row or the accounts could not be read
    Unreadable(String),
    /// a restart could not bill it again as it is ([`bill_again`](crate::fleet::bill_again), #2868)
    Billed(String),
    /// flags a restart cannot pass again
    Flags(String),
    /// its claude runs in a sandbox ([`APART`](crate::data::agents::APART), #3037)
    Sandbox(String),
}

impl Refusal {
    fn why(&self) -> &str {
        match self {
            Self::Unreadable(w) | Self::Billed(w) | Self::Flags(w) | Self::Sandbox(w) => w,
        }
    }
}

/// #2671: the kinds `R` on a header skips, in the order its question counts them (the
/// orchestrator's words, 2026-12-25). [`header_restart_ask`] counts by index.
const SKIPS: [&str; 9] = [
    "busy",
    "without a session cockpit knows",
    "with typed text",
    "that may run a background command",
    "would lose part of its session",
    "with a bill a restart can't make again",
    "with flags cockpit can't pass on",
    "in a sandbox",
    "unreadable",
];

/// #2671: `R` on the list header of `session`: one question that restarts every idle claude of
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
pub fn header_restart_ask(session: &str, panes: Vec<Pane>, opener: &str) -> Asked {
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
            Err(Refusal::Unreadable(format!(
                "tmux gave no pane id and process id for it: {:?} {:?}",
                p.id, p.pid
            )))
        } else {
            // with the claude, so the yes is for the one the question is about (#2986)
            restart_read_ask(p).map(|(ask, draft)| (crate::data::claude_id(p), ask, draft))
        };
        let (id, ask, draft) = match read {
            Ok(read) => read,
            Err(r) => {
                log(&format!("cockpit-tui: board: R on {session} skips {}: {}", p.wher, r.why()));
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
    let mut skip = SKIPS
        .iter()
        .zip(skipped)
        .filter(|(_, n)| *n > 0)
        .map(|(k, n)| format!("{n} {k}"))
        .collect::<Vec<_>>()
        .join(", ");
    // the row's R says why a pane cannot be read: so does the header, for the first
    match unread.as_slice() {
        [] => {}
        [one] => skip.push_str(&format!(" ({one})")),
        [one, rest @ ..] => skip.push_str(&format!(" ({one}, and {} more in the log)", rest.len())),
    }
    let n = targets.len();
    if n == 0 {
        let why = if skip.is_empty() { "it runs no claude".to_string() } else { skip };
        return Err(format!("nothing to restart in {session}: {why}"));
    }
    let mut text = if n == 1 {
        format!("Restart 1 idle claude in {session}? It resumes its session.")
    } else {
        format!("Restart {n} idle claudes in {session}? Each resumes its session.")
    };
    match unmarked.as_slice() {
        [] => {}
        [a] => text.push_str(&format!(" Can't tell if {a} has unsent text: it would be lost.")),
        [a, b] => text.push_str(&format!(" Can't tell if {a} and {b} have unsent text: it would be lost.")),
        [a, b, rest @ ..] => text.push_str(&format!(
            " Can't tell if {a}, {b} and {} more have unsent text: it would be lost.",
            rest.len()
        )),
    }
    if !skip.is_empty() {
        text.push_str(&format!(" Skipped: {skip}."));
    }
    let exit = exit_for("restart", &targets);
    let over = |s: &Option<String>| s.as_ref().is_some_and(|s| s.len() > EXPECT_MAX);
    if over(&exit.expect) || over(&exit.yes) {
        return Err(format!("too many to restart at once in {session}: {n}"));
    }
    Ok(Some(ConfirmAsk {
        text,
        yes: None,
        targets: Some(targets),
    }))
}

/// #2671: what a resume of pane `pane`'s claude starts it without that changes its session, by the
/// restart's own read of the pane ([`restart_read`](crate::data::restart_read)) and rules: its
/// sandbox, a bill it could not make again ([`bill_again`](crate::fleet::bill_again)), its flags
/// ([`resume_flags`](crate::layout::resume_flags)) and flags a save cannot pass again
/// ([`check_flags`](crate::layout::restore::check_flags)), in `resume restart`'s order, with the
/// pane as that read has it. `Err` with why for any of them, and when the pane cannot be read.
fn resume_changes(pane: &str) -> Result<(Pane, Vec<String>), Refusal> {
    let found = crate::data::accounts::read().map_err(Refusal::Unreadable)?;
    let read =
        crate::data::restart_read(pane, &found.accounts).ok_or_else(|| Refusal::Unreadable(format!("{pane} is gone or runs no agent")))?;
    if crate::data::agents::mark_apart(&read.pane.claude, &read.pane.pid) {
        return Err(Refusal::Sandbox(crate::data::agents::APART.into()));
    }
    if !read.bill.is_empty() {
        crate::fleet::bill_again(&read.bill, &found.accounts).map_err(Refusal::Billed)?;
    }
    let layout = read
        .layout
        .as_ref()
        .ok_or_else(|| Refusal::Unreadable("tmux's row of it is not one a layout save reads".into()))?;
    let resumed = crate::layout::resume_flags(layout).map_err(Refusal::Flags)?;
    crate::layout::restore::check_flags(&Ok(resumed.args)).map_err(Refusal::Flags)?;
    Ok((read.pane, resumed.changes))
}

/// #2671: `R`'s question, in the owner's words: the restart and that unsent text is lost, then,
/// for a claude [`Pane::busy`] doubts, that a background command may still run ([`BG_LOST`],
/// `m`'s words), and what the resume starts it without that changes its session, `changes`,
/// joined as `resume restart`'s refusal joins them. A yes covers what it names that
/// `resume restart` asks a yes for, in its refusal's order: `dropped` for `changes`, `text` when
/// the draft mark `draft` does not read `0` (with a `0` the draft gate guards the restart, and
/// text typed after the question leaves the pane), and `background` for the doubt.
pub fn ask_before_resume(p: &Pane, draft: Draft, changes: Vec<String>) -> ConfirmAsk {
    let doubt = matches!(p.busy(Asker::Person { yes: Yes::default() }), Verdict::Ask(_));
    let mut text = format!(
        "restart {} and resume its conversation? Unsent text in its prompt is lost.",
        p.full_label().spelled("·")
    );
    if doubt {
        text.push_str(&format!(" {BG_LOST}"));
    }
    let dropped = !changes.is_empty();
    if dropped {
        text.push_str(&format!(" It starts without {}.", changes.join(", ")));
    }
    let yes = Yes {
        dropped,
        text: draft != Draft::Empty,
        background: doubt,
        conversation: false,
    }
    .words();
    ConfirmAsk { text, yes, targets: None }
}

/// A confirm's question, and what a yes to it covers: the words `$COCKPIT_ACTION.yes` carries
/// (#2673), `None` for a question whose yes carries nothing past the action line.
#[derive(Clone, Debug, PartialEq)]
pub struct ConfirmAsk {
    pub text: String,
    pub yes: Option<String>,
    /// #2671: the panes a yes acts on when the read chose them, each with its own yes, as `R` on
    /// a header's ([`header_restart_ask`]); `None` for a row's key, whose pane the confirm holds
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
/// when `e` cannot go ahead: the value cannot be read, or is empty, which checks nothing.
pub fn expected(e: &Extra, p: &Pane) -> Result<Option<String>, String> {
    let Some(f) = e.expect else { return Ok(None) };
    let value = f(p).map_err(|why| format!("nothing done: {}: {why}, {} not sent", p.wher, e.verb))?;
    if value.trim().is_empty() {
        return Err(format!(
            "nothing done: {} has no {} to check, {} not sent",
            p.wher, e.checks, e.verb
        ));
    }
    Ok(Some(value))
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
    }
}

/// A confirm that is open: the action it writes on `y` and what it says.
#[derive(Clone, Debug, PartialEq)]
pub struct Confirm {
    /// what `y` acts on, in order: the one agent of a row's key, or the panes of `R` on a
    /// header (#2671), each with its `.expect` value and what a yes to it covers
    /// ([`ConfirmAsk::yes`])
    pub targets: Vec<Target>,
    pub verb: &'static str,
    /// `y`'s verb in the footer
    pub yes: &'static str,
    /// the target as the board names it, which the row of the yes ends with
    pub target: String,
    /// The row of the yes is lit, not "No, go back". A new question lights the no again.
    pub lit: bool,
    pub ask: String,
    /// #2880: the read its question waits on, while it runs: `y` does nothing then
    pub reading: Option<Reading>,
    /// #2978: the question `x` got its yes to, while it is read again: the same one kills, and
    /// another one is asked
    pub sure: Option<String>,
}

/// #2880: a confirm's read on a thread of its own ([`read_on_thread`]): its number, which its
/// answer carries, and when the key was pressed.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub seq: u64,
    pub since: Instant,
}

/// #2880: what a confirm of `e` says while its question is read.
fn checking(e: &Extra) -> String {
    format!("checking {} ...", e.reads.unwrap_or("it"))
}

/// #2978: before a question that is not the one the yes was to.
const CHANGED: &str = "This changed meanwhile: ";

/// #2880: how long a confirm's read runs before the board draws [`checking`], so a read that
/// lands sooner shows its question with nothing before it.
pub const SHOWN_AFTER: Duration = Duration::from_millis(150);

impl Confirm {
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
            yes: None,
            targets: None,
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
            // #460: a bound pane by its job, as its row names it (no mark: no glyphs here);
            // the place and the rest through the label, so both are cleaned (#1409)
            target: {
                let mut name = p.full_label();
                if !p.job.is_empty() {
                    name.title = p.job.clone();
                }
                name.spelled("·")
            },
            lit: false,
            ask: ask.text,
            reading,
            sure: None,
        }
    }

    /// #2671: `e`'s confirm on the list header of `session` while read number `seq` reads its
    /// question and its panes on a thread of its own ([`Extra::head`]): it says [`checking`] and
    /// acts on no pane until [`land`] fills it.
    pub fn header_reading(e: &Extra, session: &str, seq: u64, since: Instant) -> Self {
        Self {
            targets: vec![],
            verb: e.verb,
            yes: e.label,
            target: session.to_string(),
            lit: false,
            ask: checking(e),
            reading: Some(Reading { seq, since }),
            sure: None,
        }
    }

    /// #2978: the yes to `x`'s question, held while read number `seq` reads it again. The confirm
    /// says so at once, so a slow read shows that the `y` was taken.
    fn again(&mut self, e: &Extra, seq: u64) {
        self.sure = Some(self.ask.strip_prefix(CHANGED).unwrap_or(&self.ask).to_string());
        self.ask = checking(e);
        self.lit = false;
        self.reading = Some(Reading {
            seq,
            since: Instant::now(),
        });
    }

    pub fn exit(&self) -> Exit {
        exit_for(self.verb, &self.targets)
    }

    /// Whether the yes is lit, where a board of `area` shows the two rows to answer. `None` where it shows
    /// none: while the question is read, as nobody has read it (#2880), under the floor, and where
    /// the whole question has no room (#2671).
    pub fn rows(&self, area: Rect, g: &Glyphs) -> Option<bool> {
        let there = self.reading.is_none() && !too_small(area) && confirm_fits(area, g, self);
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
/// ([`expected`]), read before it, so the yes is for the claude the question is about. A header's
/// question holds each pane's value in its targets, so it gives none here.
pub struct KeyRead {
    pub expect: Option<String>,
    pub ask: Option<ConfirmAsk>,
}

/// #2986: [`Extra::reads`]'s job for `e` on `p`.
pub fn row_read(e: &Extra, p: &Pane) -> Result<KeyRead, String> {
    let expect = expected(e, p)?;
    let ask = (e.confirm)(p)?;
    Ok(KeyRead { expect, ask })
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
    let got = got.map(|KeyRead { expect, ask }| {
        if expect.is_some() {
            o.targets.iter_mut().for_each(|t| t.expect.clone_from(&expect));
        }
        ask
    });
    let done = match got {
        Ok(Some(ask)) if o.sure.as_ref() == Some(&ask.text) => Landed::Exit(o.exit()),
        Ok(Some(ask)) => {
            let new = if o.sure.take().is_some() { CHANGED } else { "" };
            (o.ask, o.reading, o.lit) = (format!("{new}{}", ask.text), None, false);
            // #2671: a header's read chose its panes; a row's confirm holds its one pane
            match ask.targets {
                Some(targets) => o.targets = targets,
                None => o.targets.iter_mut().for_each(|t| t.yes.clone_from(&ask.yes)),
            }
            return Landed::Asks;
        }
        Ok(None) if under.is_some() && under == o.targets.first().map(|t| t.pane.as_str()) => Landed::Exit(o.exit()),
        Ok(None) => Landed::Note(format!(
            "nothing done: the selected row moved while it was read, {} not sent",
            o.verb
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
    /// light the row of the yes, or of the no
    Light(bool),
    Help,
    Close,
}

/// `rows` is [`Confirm::rows`]: with no rows on screen only the way back and the help are taken. Enter answers
/// what is lit, and "No, go back" is lit until an arrow moves off it (#3238). An Esc and an Enter that come
/// together read as Alt+Enter, so a key with Alt answers nothing.
pub fn confirm_key(k: KeyEvent, rows: Option<bool>) -> Option<Answer> {
    if k.modifiers.contains(KeyModifiers::CONTROL) {
        return matches!(k.code, KeyCode::Char('c')).then_some(Answer::Close);
    }
    if k.modifiers.contains(KeyModifiers::ALT) {
        return None;
    }
    match (k.code, rows) {
        (KeyCode::Char('n') | KeyCode::Esc, _) | (KeyCode::Enter, Some(false)) => Some(Answer::Back),
        (KeyCode::Char('?'), _) => Some(Answer::Help),
        (KeyCode::Char('q'), _) => Some(Answer::Close),
        (KeyCode::Char('y'), Some(_)) | (KeyCode::Enter, Some(true)) => Some(Answer::Yes),
        (KeyCode::Down | KeyCode::Char('j'), Some(_)) => Some(Answer::Light(true)),
        (KeyCode::Up | KeyCode::Char('k'), Some(_)) => Some(Answer::Light(false)),
        _ => None,
    }
}

/// The confirm's footer, those keys only (D19).
pub fn confirm_hints(g: &Glyphs, c: &Confirm, rows: Option<bool>) -> Vec<(String, String)> {
    let mut ks = vec![];
    if let Some(lit) = rows {
        ks = vec![("Enter", if lit { c.yes } else { "back" }), ("y", c.yes), (g.key_updown, "move")];
    }
    ks.extend([("?", "keys"), ("esc", "back")]);
    chrome::pairs(&ks)
}

/// `?` on the confirm: its keys, and nothing it would ignore.
pub fn confirm_help_rows() -> Vec<(String, String)> {
    [
        ("", "on the confirm"),
        ("Enter", "take the lit row"),
        ("↑ ↓ j k", "move"),
        ("y", "yes, do it"),
        ("n esc", "back to the board, nothing done"),
        ("?", "this help"),
        ("q ^C", "close the board, nothing done"),
        ("", ""),
        ("", "every other key does nothing here"),
    ]
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .into()
}

/// D18 on a refresh while the confirm is open: no row moves, folds or goes,
/// so each pane keeps its state, with where it came from (#1725), and its
/// place and takes the rest of its row (the age, the message) from `new`. A
/// target that is gone closes the confirm: `Err` is the note to show.
pub fn held(c: &Confirm, old: &[Pane], new: &[Pane]) -> Result<Vec<Pane>, String> {
    if let Some(t) = c.targets.iter().find(|t| !new.iter().any(|p| p.id == t.pane)) {
        let who = old.iter().find(|p| p.id == t.pane).map_or(t.pane.as_str(), |p| p.wher.as_str());
        return Err(format!("nothing done: {who} is gone, {} not sent", c.verb));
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

/// #2671: whether the confirm's whole question and the two rows show in the board of `area`. Where they do
/// not, the board says so in place of a cut question, and nothing says yes, as below the floor.
pub fn confirm_fits(area: Rect, g: &Glyphs, c: &Confirm) -> bool {
    let at = chrome::areas(area, true);
    asked(g, c, at.body).len() + 2 <= at.rows()
}

/// The confirm's question as its lines in `body`, no wider than text that reads well.
fn asked(g: &Glyphs, c: &Confirm, body: Rect) -> Vec<String> {
    let ask = if g.ascii { c.ask.replace('·', g.dot) } else { c.ask.clone() };
    wrap(&ask, usize::from(body.width.min(86)))
}

/// The confirm in the list's place: the question, and a row for each answer while `lit` says which is lit
/// ([`Confirm::rows`]). `rows` is `body` with its margin.
fn question(f: &mut Frame, rows: Rect, body: Rect, th: &Theme, c: &Confirm, lit: Option<bool>, drawn: &mut Drawn) {
    let g = &th.g;
    let mut say = asked(g, c, body);
    // a question cut would hide what a yes loses: below its height the board asks for room
    if say.len() + 2 > usize::from(body.height) {
        let taller = "Make the window taller to read the whole question. It takes no yes until then.";
        say = wrap(taller, usize::from(body.width));
    }
    let text = Style::new().fg(th.value);
    let margin = " ".repeat(usize::from(body.x - rows.x));
    let mut lines: Vec<Line> = say.into_iter().map(|l| Line::styled(format!("{margin}{l}"), text)).collect();
    if lines.len() + 3 <= usize::from(body.height) {
        lines.push(Line::default());
    }
    let target = if g.ascii { c.target.replace('·', g.dot) } else { c.target.clone() };
    let yes = format!("{}{} {target}", c.yes[..1].to_uppercase(), &c.yes[1..]);
    for (i, a) in ["No, go back", &yes].iter().enumerate().filter(|_| lit.is_some()) {
        let lit = lit == Some(i == 1);
        let st = if lit { text.add_modifier(Modifier::BOLD) } else { text };
        let gap = " ".repeat(margin.len().saturating_sub(1));
        if let Some(at) = rows.rows().nth(lines.len()) {
            drawn.add(at, Hit::Answer(i));
        }
        lines.push(Line::from(vec![
            chrome::lit(th, lit),
            Span::styled(format!("{gap}{}", g.trunc_middle(a, usize::from(body.width))), st),
        ]));
    }
    f.render_widget(Paragraph::new(lines), rows);
}

const DRAW_BUDGET: u8 = 5;

fn transient(e: &std::io::Error) -> bool {
    matches!(e.kind(), std::io::ErrorKind::Interrupted | std::io::ErrorKind::WouldBlock)
}

/// What the worker needs from the key loop to capture what is on screen.
#[derive(Clone, Debug)]
pub struct Want {
    pub area: Rect,
    /// the tiles on screen, each with the rows it draws ([`tiles_of`]); none for the list, which captures `pick`
    pub tiles: Vec<(String, usize)>,
    /// the list's selected agent, by pane id; `None` on a header
    pub pick: Option<String>,
}

/// The captures one fetch makes, `(pane id, rows)`, for the panes `ps` the
/// read gave (`ok`: the read worked). Each is a fork, so only what is on
/// screen: the visible tiles, or the list's selection when its right pane
/// shows (#284), one capture at most. A server that did not answer
/// list-panes fails every capture too, and the last ones stay.
pub fn captures(ps: &[Pane], ok: bool, want: &Want) -> Vec<(String, usize)> {
    if want.tiles.is_empty() {
        let rows = pane_rows(want.area);
        return split_pick(ps, ok, want)
            .filter(|_| rows > 0)
            .map(|id| vec![(id.clone(), rows)])
            .unwrap_or_default();
    }
    let there = |id: &str| ok && ps.iter().any(|p| p.id == id);
    want.tiles.iter().filter(|(id, _)| there(id)).cloned().collect()
}

/// The tiles a board of `area` shows, and the rows of screen each draws.
fn tiles_of(ps: &[Pane], area: Rect, sel: usize, top: usize) -> Vec<(String, usize)> {
    let (_, top, g) = fit(area, ps.len(), sel, top);
    let tile_h = chrome::areas(area, true).rows() / g.rows_shown;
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
    /// every tmux session, agents or not, off the last good read
    pub sessions: BTreeSet<String>,
    /// #1738: `@cockpit_poll_err` off the last good read, as `panes`: a failed read keeps it, and
    /// the header's stale age says the read failed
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
    work(&mut rx, want, |fresh, want| {
        let t0 = Instant::now();
        let mut parts = Parts::default();
        if fresh {
            // an Err is a list-panes tmux failed, or a listing it cut at each read; keep the
            // last good tile list rather than blanking the board on one failed read
            // the board waits for no git scan: the next read takes what lands
            // its subagents are the subagent thread's to read ([`sub_reader`], #2876)
            match list_fleet(Duration::ZERO, false) {
                Ok(got) => (parts, fleet, fail) = (got.parts, got, None),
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
            caps.into_iter()
                .map(|(id, rows)| (id.clone(), crate::data::screen(&id, rows)))
                .collect()
        };
        parts.previews = shot.elapsed();
        let snap = Snapshot {
            panes: fleet.panes.clone(),
            pvs,
            took: t0.elapsed(),
            parts,
            fail: fail.clone(),
            sessions: fleet.sessions.clone(),
            poll_err: fleet.poll_err.clone(),
            fresh,
            unread: crate::data::subagents::take_unread(),
        };
        tx.send(snap).is_ok()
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

/// The list's pick, when the read worked, still has it, and the right pane shows:
/// the one pane the list captures.
fn split_pick<'a>(ps: &[Pane], ok: bool, want: &'a Want) -> Option<&'a String> {
    want.pick
        .as_ref()
        .filter(|id| ok && list_w(want.area.width).is_some() && ps.iter().any(|p| p.id == **id))
}

/// The agent whose screen the board wants: the list's selection when the right
/// pane shows on `area`; `None` on a header, in the tiles and under 96 columns.
pub fn pick_of(list: bool, area: Rect, nav: &Nav, ps: &[Pane]) -> Option<String> {
    (list && list_w(area.width).is_some())
        .then(|| nav.pane(ps).map(|p| p.id.clone()))
        .flatten()
}

/// Whether `cur` is a new pick, which the worker must hear of now; it becomes
/// `pick`. The same selection redrawn asks nothing, so a tick captures once.
pub fn repick(pick: &mut Option<String>, cur: Option<String>) -> bool {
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
    let active = crate::data::tmux(&["display-message", "-p", "#{E:@cockpit_at}"])
        .unwrap_or_default()
        .trim()
        .to_string();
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
    let (mut list, mut nav) = (true, Nav::new(Sel::Head(String::new()), saved.folds));
    // a kept filter comes back kept: the list narrowed, the field closed
    nav.filter = saved.filter.unwrap_or_default();
    let push = Push::start();
    // no text box to paste into
    let mut term = match crate::backend::init(false, true) {
        Ok(t) => t,
        Err(e) => {
            // Push::start() already listed the channel and exit() skips Drop
            crate::push::cleanup();
            crate::out::err_line(format_args!("cockpit-tui: {e}"));
            std::process::exit(1);
        }
    };
    let (mut panes, mut pvs) = (Vec::<Pane>::new(), Vec::<Option<String>>::new());
    // every tmux session at the last good read, for which folds to keep
    let mut sessions = BTreeSet::<String>::new();
    // #1738: @cockpit_poll_err at the last good read, which the header shows
    let mut poll_err = String::new();
    // previews survive between snapshots, so a tile scrolled into view shows
    // its last capture instead of a false "capture failed"
    let mut seen: HashMap<String, Option<String>> = HashMap::new();
    let (mut sel, mut top, mut loaded) = (0usize, 0usize, false);
    let mut help: Option<usize> = None;
    // what is open over the board (#252), while it is open
    let mut overlay: Option<Overlay> = None;
    // D16: when the last good read was, and how many have failed since
    let (mut reads, mut stale_shown) = (Reads::new(Instant::now()), None::<u64>);
    let mut last_hash = 0u64;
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

    let (want_tx, want_rx) = mpsc::channel::<Ask>();
    let (snap_tx, snap_rx) = mpsc::channel::<Snapshot>();
    let first = Want {
        area: area(term.size().unwrap_or_default()),
        tiles: vec![],
        pick: None,
    };
    // the size the captures were last cut to, which a resize event may not move
    let mut sized = first.area;
    std::thread::spawn(move || worker(want_rx, snap_tx, first));
    // a failed send means the worker is gone, which the snapshot arm notices
    let ask = |kind: Kind, area: Rect, pick: &Option<String>, tiles: &[(String, usize)]| {
        let (pick, tiles) = (pick.clone(), tiles.to_vec());
        let _ = want_tx.send(Ask {
            kind,
            want: Want { area, tiles, pick },
        });
    };
    // #284: the agent whose screen the list's right pane shows, as last asked for
    let mut pick: Option<String> = None;
    // the tiles on screen, as last asked for
    let mut tiles: Vec<(String, usize)> = vec![];
    // #3281: `^L` sorts the rows once its read is there
    let mut sort = false;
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
                Landed::Note(msg) => note = Some(Note::failed(msg, Instant::now())),
                Landed::Asks | Landed::Dropped => {}
            }
        }
        // #2876: subagent reads that landed fill their panes
        let (landed, unread) = subs.poll(Instant::now());
        if landed && subs.fill(&mut panes) {
            nav.settle(&panes, list_room(area(term.size().unwrap_or_default())));
            dirty = true;
        }
        dirty |= note_hooks(&mut note, &mut reads_told, || unread, Instant::now());
        if !checking_drawn && confirm.as_ref().is_some_and(|c| c.reading.is_some() && c.shown(Instant::now())) {
            (checking_drawn, dirty) = (true, true);
        }
        match snap_rx.try_recv() {
            Ok(s) => {
                let t0 = Instant::now();
                let d = drain(s, snap_rx.try_iter(), &mut reads, Instant::now());
                let (s, fetched) = (d.snap, d.fetched);
                let ok = s.fail.is_none();
                // #2876: the fetch's unread panes, for the subagent thread's order once the
                // selection is placed; none before the first rows are drawn
                let fetched_panes = (ok && fetched.is_some() && unpainted.is_none()).then(|| s.panes.clone());
                dirty |= !ok;
                if ok {
                    sessions = s.sessions;
                }
                poll_err = s.poll_err;
                // an agent that ends moves the tiles after it, so the selected one can move
                let on = panes.get(sel).map(|p| p.id.clone());
                let was = std::mem::take(&mut panes);
                // D18: a confirm holds the rows still, and closes if its target went
                match confirm.as_ref().map(|c| held(c, &was, &s.panes)) {
                    None if sort && ok && fetched.is_some() => {
                        (sort, dirty) = (false, true);
                        panes = sorted(s.panes);
                    }
                    None => panes = arrange(&was, s.panes),
                    Some(_) if !ok => panes = was,
                    Some(Ok(ps)) => panes = arrange(&was, ps),
                    Some(Err(msg)) => {
                        confirm = None;
                        note = Some(Note::failed(msg, Instant::now()));
                        panes = arrange(&was, s.panes);
                        dirty = true;
                    }
                }
                // #1506: the popup closes when its pane's ask goes or another takes its place
                if ok
                    && let Some(Overlay::Ask { pane, popup }) = &overlay
                    && let Some(why) = popup.gone(panes.iter().find(|p| &p.id == pane).and_then(|p| p.ask.as_ref()))
                {
                    note = Some(Note::timed(why.to_string(), NOTE_TTL, Instant::now()));
                    overlay = None;
                    dirty = true;
                }
                seen.retain(|id, _| panes.iter().any(|p| &p.id == id));
                seen.extend(s.pvs);
                pvs = pvs_of(&panes, &seen);
                let here = area(term.size().unwrap_or_default());
                if ok
                    && !panes.is_empty()
                    && let Some(w) = want.take()
                {
                    sel = open_sel(&panes, w.as_deref(), &active);
                    nav.sel = Sel::Pane(panes[sel].id.clone());
                }
                if let Some(ps) = &fetched_panes {
                    subs.order(ps, under(list, &nav, &panes, sel).as_deref());
                }
                subs.fill(&mut panes);
                nav.seen.now = crate::data::sessions::now();
                nav.settle(&panes, list_room(here));
                // by identity, as the list (D5). One that is gone leaves its place to the next
                if let Some(id) = on.filter(|id| panes.iter().any(|p| p.id == *id)) {
                    sel = tile_of(&panes, &id);
                }
                (sel, top, _) = fit(here, panes.len(), sel, top);
                let mut extra = gate_extra(&panes, &pvs);
                // #1738: a message that comes or goes with the tiles the same redraws too
                extra.push_str("\u{2}poll");
                extra.push_str(&poll_err);
                if list {
                    extra.push_str(&nav.tree_gate(&panes));
                    extra.push_str(read_gate(pick.as_deref(), &seen));
                }
                let h = hash_rows(&panes, &extra);
                if h != last_hash || !loaded {
                    last_hash = h;
                    dirty = true;
                }
                loaded = true;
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
                dirty |= note_hooks(&mut note, &mut reads_told, || s.unread.clone(), Instant::now());
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => break,
        }
        // #284: a new selection needs its screen now, not at the next second
        if dirty {
            let here = area(term.size().unwrap_or_default());
            if repick(&mut pick, pick_of(list, here, &nav, &panes)) {
                forget(&mut seen, pick.as_deref());
                ask(Kind::Look, here, &pick, &tiles);
            }
            // and so do tiles that came into view
            let now = if list { vec![] } else { tiles_of(&panes, here, sel, top) };
            if now != tiles {
                tiles = now;
                ask(Kind::Look, here, &pick, &tiles);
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
            let v = View {
                panes: &panes,
                pvs: shown(pick.as_deref(), &seen, &pvs),
                th: &th,
                sel,
                top,
                active: &active,
                note: note.as_ref(),
                help,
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
            match taps.draw(&mut term, |f| {
                let board = render(f, f.area(), &v);
                overlay.as_ref().map_or(board, |o| o.render(f, f.area(), &th))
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
        // a push only pulls the next fetch forward, so a missed wake costs one
        // second and never a hang; a resize to a new size recaptures now
        let size = || area(term.size().unwrap_or_default());
        let resize = matches!(got, Some(Input::Nothing)).then(size);
        if let Some(here) = resize {
            nav.settle(&panes, list_room(here));
        }
        let t = turn(push.pending(), resize, &mut sized);
        let here = size();
        for k in t.asks {
            ask(k, here, &pick, &tiles);
        }
        dirty |= t.redraw;
        let room = list_room(here);
        let mut tapped = taps.tapped();
        let k = match got {
            Some(Input::Key(k)) => k,
            Some(Input::Row(i)) => {
                // a question that is not drawn yet has the keys already
                if !wait.takes_tap() || confirm.is_some() {
                    continue;
                }
                dirty = true;
                note = note.filter(|n| n.ttl.is_some());
                let lit = if list {
                    nav.tap(i, &panes, room)
                } else {
                    std::mem::replace(&mut sel, i) == i
                };
                if !lit {
                    continue;
                }
                if list && nav.field {
                    nav.find_act(FindKey::Keep, &panes, room);
                }
                tapped = true;
                KeyCode::Enter.into()
            }
            Some(Input::Answer(i)) => {
                let Some(c) = &mut confirm else { continue };
                let Some(lit) = c.rows(here, &th.g) else { continue };
                dirty = true;
                c.lit = i == 1;
                if lit != c.lit {
                    continue;
                }
                tapped = true;
                KeyCode::Enter.into()
            }
            Some(Input::Mouse(m)) => {
                let down = m.kind == MouseEventKind::ScrollDown;
                let covered = confirm.is_some() || help.is_some() || overlay.is_some() || too_small(here) || panes.is_empty();
                if !(down || m.kind == MouseEventKind::ScrollUp) || covered {
                    continue;
                }
                dirty = true;
                if list {
                    nav.wheel(down, &panes, room);
                } else {
                    (sel, top) = wheel(down, sel, panes.len(), &grid(here, panes.len()), top);
                }
                continue;
            }
            Some(Input::Nothing) | None => continue,
        };
        dirty = true;
        let here = area(term.size().unwrap_or_default());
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
            let rows = here.height.saturating_sub(2) as usize;
            let n = if confirm.is_some() {
                confirm_help_rows().len()
            } else {
                help_rows(&th.g, list).len()
            };
            help = chrome::scroll(k.code, t, n.saturating_sub(rows), rows);
            continue;
        }
        if k.code == KeyCode::Enter && !tapped && !wait.takes_enter(ms()) {
            continue;
        }
        // the confirm owns the keyboard: every key it does not name does nothing (D18)
        if let Some(c) = &mut confirm {
            match confirm_key(k, c.rows(here, &th.g)) {
                // a tap on a hint that is not lit yet only lights the yes, as one on its row does
                Some(Answer::Yes) if tapped && !c.lit => c.lit = true,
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
                            move || kill_ask(&p).map(|ask| KeyRead { expect: None, ask }),
                            read_tx.clone(),
                        );
                        continue;
                    }
                    let e = c.exit();
                    (action_line, expect, yes) = (Some(e.line), e.expect, e.yes);
                    break;
                }
                Some(Answer::Light(yes)) => c.lit = yes,
                Some(Answer::Back) => {
                    // the rows the confirm held may be old: a fetch, paced
                    confirm = None;
                    ask(Kind::Soon, here, &pick, &tiles);
                }
                Some(Answer::Help) if !too_small(here) => help = Some(0),
                Some(Answer::Close) => break,
                _ => {}
            }
            continue;
        }
        // the esc ladder (7.1); under the floor the card's esc closes
        if k.code == KeyCode::Esc && k.modifiers.is_empty() && !too_small(here) {
            let sticky = note.as_ref().is_some_and(|n| n.ttl.is_none());
            match esc_step(sticky, overlay.is_some(), list && nav.field, list && nav.filtering()) {
                EscStep::Note => note = None,
                // the overlay's own help takes its esc first
                EscStep::Overlay => {
                    if let Some(o) = &mut overlay
                        && o.key(&th, k.code, here) == Step::Close
                    {
                        overlay = None;
                    }
                }
                EscStep::Field | EscStep::Filter => nav.clear_find(&panes, list_room(here)),
                EscStep::Board => break,
            }
            continue;
        }
        if let Some(o) = &mut overlay {
            match o.key(&th, k.code, here) {
                Step::Stay => {}
                Step::Close => overlay = None,
                Step::Jump => {
                    if let Overlay::Ask { pane, .. } = o {
                        action_line = Some(format!("jump {pane}"));
                    }
                    break;
                }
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
        // the field has the keys: every printable key is text, q and x included (D14)
        if list && nav.field && !too_small(here) && !panes.is_empty() {
            match find_key(k) {
                Some(FindKey::Close) => break,
                Some(FindKey::Help) => help = Some(0),
                Some(FindKey::Refresh) => {
                    sort = true;
                    ask(Kind::Now, here, &pick, &tiles);
                }
                Some(fk) => nav.find_act(fk, &panes, list_room(here)),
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
                Act::Refresh => ask(Kind::Now, here, &pick, &tiles),
                _ => {}
            }
            continue;
        }
        let g = grid(here, panes.len());
        let room = list_room(here);
        // #3281: the one that newly waits comes to the top with the rest, sorted, and is selected
        if a == Act::NextNeeds
            && let Some(id) = newly(&panes, list.then_some(&nav)).first().map(|p| p.id.clone())
        {
            panes = sorted(std::mem::take(&mut panes));
            pvs = pvs_of(&panes, &seen);
            sel = tile_of(&panes, &id);
            (sel, top, _) = fit(here, panes.len(), sel, 0);
            nav.go(id, &panes, room);
            continue;
        }
        // the agent the act keys work on; `None` on a list header, which offers none
        let p = if list { nav.pane(&panes) } else { Some(&panes[sel]) };
        let id = p.map(|p| p.id.clone()).unwrap_or_default();
        match (a, p) {
            (Act::Quit, _) => break,
            (Act::Help, _) => help = Some(0),
            (Act::Refresh, _) => {
                sort = true;
                ask(Kind::Now, here, &pick, &tiles);
            }
            (Act::Find, _) => nav.open_find(&panes, room),
            (Act::Layout, _) => {
                // the selection crosses over by identity; a header gives its first agent
                if list {
                    sel = tile_of(&panes, &sel_id(&panes, &nav));
                    (sel, top, _) = fit(here, panes.len(), sel, 0);
                } else {
                    nav.sel = Sel::Pane(id);
                    nav.settle(&panes, room);
                }
                list = !list;
            }
            // ↵ on a header toggles its fold (D4)
            (Act::Jump, None) => nav.act(Act::Toggle, &panes, room),
            // #2671: an extra with a header action, on the selected header's session
            (Act::Extra(c), None) if list => {
                let (Some(e), Sel::Head(s)) = (extra(c), &nav.sel) else {
                    continue;
                };
                let Some(head) = e.head else { continue };
                // #2880: one read at a time, as on a row
                if read_runs.iter().any(|(_, what)| *what == e.reads) {
                    let msg = format!("{s} {} still reading {}, {} not sent", th.g.dot, e.reads.unwrap_or("it"), e.verb);
                    note = Some(Note::timed(msg, SHORT_NOTE, Instant::now()));
                    continue;
                }
                // what the person sees is what is acted on: the rows a filter keeps, and all of a
                // folded group, as folds hide no agent from the header's count
                let ps: Vec<Pane> = panes
                    .iter()
                    .filter(|p| session(p) == s && find_match(p, &nav.filter))
                    .cloned()
                    .collect();
                read_seq += 1;
                checking_drawn = false;
                read_runs.push((read_seq, e.reads));
                confirm = Some(Confirm::header_reading(e, s, read_seq, Instant::now()));
                let (s, opener) = (s.clone(), active.clone());
                read_on_thread(
                    read_seq,
                    move || head(&s, ps, &opener).map(|ask| KeyRead { expect: None, ask }),
                    read_tx.clone(),
                );
                continue;
            }
            (Act::Ask | Act::Review | Act::Panel | Act::Info | Act::Extra(_), None) => {}
            // #313: a tree that would get no line: a folded group, or no slack
            (Act::Tree, Some(p)) if !p.subs.is_empty() && !nav.shows(&panes, &p.id) => {
                let msg = format!("{} {} no room for its subagent tree", p.wher, th.g.dot);
                note = Some(Note::timed(msg, SHORT_NOTE, Instant::now()));
            }
            (Act::Extra(c), Some(p)) => {
                let Some(e) = extra(c) else { continue };
                if !(e.offered)(p) {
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
                    confirm = Some(Confirm::reading(e, p, read_seq, Instant::now()));
                    let p = p.clone();
                    read_on_thread(read_seq, move || row_read(e, &p), read_tx.clone());
                    continue;
                }
                let value = match expected(e, p) {
                    Ok(value) => value,
                    Err(msg) => {
                        note = Some(Note::failed(msg, Instant::now()));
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
                    Err(msg) => note = Some(Note::failed(msg, Instant::now())),
                }
            }
            (Act::Jump, Some(_)) => {
                action_line = Some(format!("jump {id}"));
                break;
            }
            (Act::Review, Some(_)) => {
                action_line = Some(format!("review {id}"));
                break;
            }
            // The whole layout, not this agent, so a header opens it too. The pane named is the
            // one the board comes back to: a header's first agent, as `v` takes it.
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
            (Act::Ask, Some(p)) => match ask_go(p) {
                AskGo::Popup(a) => {
                    overlay = Some(Overlay::Ask {
                        pane: id,
                        popup: Popup::open(a.clone()),
                    })
                }
                AskGo::Jump => {
                    action_line = Some(format!("jump {id}"));
                    break;
                }
                AskGo::NotWaiting => {
                    let msg = format!(
                        "{} is not waiting on you {} {} jumps there, /btw asks it while it works",
                        p.wher, th.g.dot, th.g.enter
                    );
                    note = Some(Note::timed(msg, SHORT_NOTE, Instant::now()));
                }
            },
            _ if list => nav.act(a, &panes, room),
            _ => {
                (sel, top) = moved(a, sel, panes.len(), &g, top, &panes);
            }
        }
    }
    crate::backend::restore(crate::backend::Screen::Stdout, false);
    // the selection the next board opens on, this trip's or the next prefix w's
    // a quit before a good read placed the selection would save row 0 over the kept one
    if let (Some(p), false) = (&path, crate::data::readonly() || panes.is_empty() || want.is_some()) {
        let id = if list {
            sel_id(&panes, &nav)
        } else {
            panes[sel.min(panes.len() - 1)].id.clone()
        };
        let folds = kept_folds(&nav.folds, &sessions);
        let filter = nav.filtering().then(|| nav.filter.clone());
        if let Err(e) = write_state(
            p,
            &Saved {
                sel: Some(id),
                folds,
                filter,
            },
        ) {
            crate::out::err_line(format_args!("cockpit-tui: cannot write {}: {e}", p.display()));
        }
    }
    action_line.map(|line| Exit { line, expect, yes })
}
