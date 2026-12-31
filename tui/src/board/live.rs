//! The agent's screen on the board (`w`, #3281): where it stands, how much of it is read, and how it is drawn. In a wide
//! window it is at the right of the details and the list, which stay where they are. In a narrow one it stands in the
//! place of the details.

use super::top::{self, Plan};
use super::{Nav, View, commits_in_rows, screen};
use crate::chrome::{self, Drawn, Hit};
use crate::data::Pane;
use crate::theme::Theme;
use ansi_to_tui::IntoText;
use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// From this width the screen stands beside the list.
const BESIDE: u16 = 150;
/// The rows it takes over the list in a narrow window, where the list has them to give: the agent, 14 rows under an empty
/// one, and the line over the list.
const ROWS: u16 = 17;
/// The rows of the list that it leaves. A list that has no more keeps all of them, and the screen has the rows of the
/// details. In a low window that has no room for the details and the whole list, the screen takes all but [`LIST_LOW`].
const LIST: u16 = 6;
const LIST_LOW: u16 = 3;
/// From this height it has an empty row under the agent.
const GAP_FROM: u16 = 11;

/// The agent whose screen the board shows, by pane id, and the rows and cells of it that are read.
#[derive(Clone, Debug, PartialEq)]
pub struct Shot {
    pub id: String,
    pub rows: usize,
    pub cols: usize,
}

/// What stands over the list on a board whose whole screen is `area`: the parts of the details and the rows, the line under
/// them counted. `low`: the window had no room for the details and the whole list when the board opened.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    area: Rect,
    low: bool,
    plan: Plan,
    pub(super) rows: u16,
}

/// How the list stood when the screen came.
#[derive(Clone, Debug, PartialEq)]
pub struct Back {
    sel: String,
    top: usize,
    held: Option<(String, usize)>,
}

/// A board of `area` as the part with the details and the list, and with `live` in a wide window the part at the right of
/// it. The column between them has the line.
pub(super) fn split(area: Rect, live: bool) -> (Rect, Option<Rect>) {
    if !live || area.width < BESIDE {
        return (area, None);
    }
    let width = area.width * 53 / 100;
    let side = Rect {
        x: area.x + width + 1,
        width: area.width - width - 1,
        ..area
    };
    (Rect { width, ..area }, Some(side))
}

/// The columns the box goes out of `at` at the left.
fn margin(at: Rect) -> u16 {
    u16::from(at.width >= 46)
}

/// The rows of the screen that a box under it leaves.
const SCREEN: u16 = 3;

/// The row the agent has in `at`, the text of its screen under it, and under that the box, which asks for `rows`. A box
/// that nobody writes in goes where it leaves no room for the screen.
fn parts(at: Rect, rows: u16, writes: bool) -> (Rect, Rect, Rect) {
    let over = (1 + u16::from(at.height >= GAP_FROM)).min(at.height);
    let under = at.height - over;
    let rows = match under.saturating_sub(SCREEN) {
        room if room < 3 && !writes => 0,
        room => rows.min(room.max(3)).min(under),
    };
    // an empty row over the box, where the screen has rows to give
    let air = u16::from(rows > 0 && under - rows >= GAP_FROM);
    let text = Rect {
        y: at.y + over,
        height: under - rows - air,
        ..at
    };
    // its border stands in the margin, where that has two columns
    let out = margin(at);
    let below = Rect {
        x: at.x.saturating_sub(out),
        y: text.bottom() + air,
        width: at.width + out,
        height: rows,
    };
    (
        Rect {
            height: at.height.min(1),
            ..at
        },
        text,
        below,
    )
}

impl Nav {
    /// The part over the list on a board of `area`, and its rows, the line under it counted: as [`Nav::set_place`] left it.
    pub(super) fn head(&self, ps: &[Pane], area: Rect) -> (Plan, u16) {
        let area = screen(area);
        let place = self.place.clone().filter(|p| p.area == area);
        let place = place.unwrap_or_else(|| self.place_in(ps, area, None));
        (place.plan, place.rows)
    }

    /// Works out what stands over the list when the board opens on `area` and when its size changes. In between only `w`
    /// and `d` do it again ([`Nav::place_again`]). An agent that comes or goes does not, so the list never moves by itself.
    pub fn set_place(&mut self, ps: &[Pane], area: Rect) {
        let area = screen(area);
        let was = self.place.as_ref().filter(|_| self.placed);
        if was.is_none_or(|p| p.area != area) {
            let low = was.filter(|p| p.area.height == area.height).map(|p| p.low);
            self.place = Some(self.place_in(ps, area, low));
        }
    }

    pub(super) fn place_again(&mut self, ps: &[Pane]) {
        self.place = self.place.as_ref().map(|p| self.place_in(ps, p.area, Some(p.low)));
    }

    /// What stands over the list of `ps` on a whole board of `area`. `low`: whether the window is, where that is known.
    fn place_in(&self, ps: &[Pane], area: Rect, low: Option<bool>) -> Place {
        let at = chrome::room(area).body;
        let air = !chrome::roomy(area);
        let len = |done| u16::try_from(super::rows(ps, "", done).len()).unwrap_or(u16::MAX);
        let commit = !commits_in_rows(at.width);
        let of = |list| Plan::of(at.height, list, air, commit);
        let mut plan = of(len(self.open()));
        // the agents under the done line don't count, or the list would get shorter when they come
        let list = len(false);
        let closed = of(list);
        // the popup is as high as the board needs, so one that opens without room for all of it has a low window around it
        let low = low.unwrap_or(air && !(closed.whole() && closed.commit == commit));
        let mut rows = plan.rows();
        let (left, side) = split(area, self.live);
        if side.is_some() {
            // the commits leave the rows, and the agent's own takes a row that the frame leaves free, so that the list stays
            plan.commit |= plan.whole() && !commits_in_rows(chrome::room(left).body.width);
        } else if self.live {
            rows = rows.max(match low {
                _ if closed.whole() && list <= LIST => closed.rows(),
                true => at.height.saturating_sub(LIST_LOW),
                false => (ROWS + u16::from(air)).min(at.height.saturating_sub(LIST)),
            });
        }
        Place { area, low, plan, rows }
    }

    /// Where the agent's screen stands on a board of `area`, with the agent's own row. None while it is hidden.
    fn live_at(&self, ps: &[Pane], area: Rect) -> Option<Rect> {
        if !self.live {
            return None;
        }
        let area = screen(area);
        let (_, side) = split(area, true);
        let at = chrome::room(side.unwrap_or(area)).body;
        let (plan, mut rows) = self.head(ps, area);
        if self.covers(area) {
            rows = at.height + 1;
        }
        let air = u16::from(plan.air).min(at.height);
        let height = if side.is_some() {
            at.height
        } else {
            rows.min(at.height + 1).saturating_sub(1)
        };
        Some(Rect {
            y: at.y + air,
            height: height.saturating_sub(air),
            ..at
        })
    }

    /// Whether the screen and its box have the whole board of `area`, as they do in a low window while a person writes.
    pub(super) fn covers(&self, area: Rect) -> bool {
        let low = self.place.as_ref().is_some_and(|p| p.low);
        self.live && low && self.msg.writes().is_some() && split(screen(area), true).1.is_none()
    }

    /// The agent whose screen shows: the one a person writes to, else the selected one.
    pub(super) fn watched<'a>(&self, ps: &'a [Pane]) -> Option<&'a Pane> {
        match self.msg.writes() {
            Some(id) => ps.iter().find(|p| p.id == id),
            None => self.pane(ps),
        }
    }

    /// Where the parts of the agent's screen stand on a board of `area`.
    fn live_parts(&self, ps: &[Pane], area: Rect, th: &Theme) -> Option<(Rect, Rect, Rect)> {
        let at = self.live_at(ps, area)?;
        let rows = self.msg.rows(at.width + margin(at), self.watched(ps), th);
        Some(parts(at, rows, self.msg.writes().is_some()))
    }

    /// How wide the box is on a board of `area`, or 0.
    pub(super) fn box_width(&self, ps: &[Pane], area: Rect) -> u16 {
        self.live_at(ps, area).map_or(0, |at| at.width + margin(at))
    }

    /// The screen that a board of `area` shows, none while it is hidden or has no room, or with no agent selected.
    pub(super) fn shot(&self, ps: &[Pane], area: Rect, th: &Theme) -> Option<Shot> {
        let (_, text, _) = self.live_parts(ps, area, th)?;
        let p = self.watched(ps).filter(|_| text.height > 0)?;
        Some(Shot {
            id: p.id.clone(),
            rows: text.height.into(),
            cols: text.width.into(),
        })
    }

    /// `w`: shows or hides the agent's screen. Hidden, the list stands as it did before, but with the selection in sight.
    pub fn toggle_live(&mut self, ps: &[Pane], area: Rect) {
        self.live = !self.live;
        let back = if self.live {
            self.back = Some(Back {
                sel: self.sel.clone(),
                top: self.top,
                held: self.held.clone(),
            });
            None
        } else {
            self.back.take()
        };
        self.set_place(ps, area);
        self.place_again(ps);
        let room = self.list_room(ps, area);
        if let Some(back) = back {
            self.set_room(ps, self.fit(room));
            let rows = self.rows(ps);
            (self.top, self.row) = (back.top, self.find(&rows, ps).unwrap_or(self.row));
            self.held = back.held.filter(|_| back.sel == self.sel);
        }
        self.settle(ps, room);
    }
}

/// Draws the agent's screen on a board of `area`, the newest line on the last row, with the box for a message under it,
/// and in a wide window the line at its left. A tap on the box goes in.
pub(super) fn draw(f: &mut Frame, area: Rect, v: &View, nav: &Nav, drawn: &mut Drawn) {
    let Some((who, text, below)) = nav.live_parts(v.panes, area, v.th) else {
        return;
    };
    let th = v.th;
    let (_, side) = split(screen(area), true);
    if let Some(side) = side {
        let line = vec![Line::raw(th.g.plain.vertical_left); usize::from(side.height)];
        let edge = Rect {
            x: side.x - 1,
            width: 1,
            ..side
        };
        f.render_widget(Paragraph::new(line).style(Style::new().fg(th.faint)), edge);
    }
    let p = nav.watched(v.panes);
    if below.height > 0 && (p.is_some() || nav.msg.writes().is_some()) {
        nav.msg.draw(f, below, p, th);
        if nav.msg.writes().is_none() && !v.lost {
            drawn.add(below, Hit::Key(KeyCode::Tab.into()));
        }
    }
    let Some(p) = p else { return };
    let word = side.map(|_| "Live");
    f.render_widget(top::first(p, nav.clock, usize::from(who.width), word, th), who);
    let pv = v
        .panes
        .iter()
        .position(|o| o.id == p.id)
        .and_then(|i| v.pvs.get(i))
        .map(|o| o.as_deref());
    let rows = screen_lines(pv, usize::from(text.height), usize::from(text.width), true, th);
    f.render_widget(Paragraph::new(rows), text);
}

/// The mark on a screen line cut at the pane's edge, one cell in both tiers:
/// the ellipsis is three in ascii, and a pane line may end in `…` of its own.
const CLIP_MARK: (&str, &str) = ("›", ">");

/// The screen in `h` rows of `w` cells: ANSI kept, drawn from the top. A line that is too long goes on in the next
/// row with `wrap` ([`crate::data::wrap_row`]), and else ends in [`CLIP_MARK`]. The worker has chosen
/// the view already (`data::view`), whose last row is its anchor, so a view
/// taller than `h` (the terminal shrank since) keeps its last rows. `pv` is as
/// `View::pvs` holds it.
pub(super) fn screen_lines(pv: Option<Option<&str>>, h: usize, w: usize, wrap: bool, th: &Theme) -> Vec<Line<'static>> {
    let say = |t: &str, c| vec![Line::from(Span::styled(th.g.trunc(t, w), Style::new().fg(c)))];
    let text = match pv {
        None => return say("reading the screen \u{2026}", th.meta),
        // a failed capture is a gone pane, never a quiet one (the tiles' rule)
        Some(None) => return say("capture failed", th.needs),
        Some(Some(t)) => t,
    };
    let lines: Vec<Line<'static>> = text.as_bytes().into_text().unwrap_or_default().lines.iter().map(lay).collect();
    if lines.iter().all(|l| cols(l) == trailing_blanks(l)) {
        return if wrap { say("The screen is empty.", th.meta) } else { vec![] };
    }
    let mark = Span::styled(if th.g.ascii { CLIP_MARK.1 } else { CLIP_MARK.0 }, Style::new().fg(th.meta));
    let out: Vec<Line> = lines
        .iter()
        .flat_map(|l| if wrap { wrapped(l, w) } else { vec![clip(l, w, &mark)] })
        .collect();
    out[out.len().saturating_sub(h)..].to_vec()
}

/// A laid line over as many rows of `w` cells as [`crate::data::wrap_row`] gives it.
fn wrapped(l: &Line<'static>, w: usize) -> Vec<Line<'static>> {
    let text: String = l.spans.iter().map(|s| s.content.as_ref()).collect();
    let rows = crate::data::wrap_row(&text, w);
    if let [_] = rows[..] {
        // what still passes the edge is a frame or blanks
        return vec![clip(l, w, &Span::raw(""))];
    }
    let row = |(at, pad): (std::ops::Range<usize>, usize)| {
        let mut spans = vec![Span::raw(" ".repeat(pad))];
        let mut from = 0;
        for sp in &l.spans {
            let (a, b) = (at.start.max(from), at.end.min(from + sp.content.len()));
            if a < b {
                spans.push(Span::styled(sp.content[a - from..b - from].to_string(), sp.style));
            }
            from += sp.content.len();
        }
        Line::from(spans).style(l.style)
    };
    rows.into_iter().map(row).collect()
}

/// A line as the terminal lays it out ([`crate::data::lay_text`]).
fn lay(l: &Line<'static>) -> Line<'static> {
    let mut col = 0;
    let spans: Vec<Span<'static>> = l
        .spans
        .iter()
        .map(|sp| Span::styled(crate::data::lay_text(&sp.content, &mut col), sp.style))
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
