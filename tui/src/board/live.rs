//! The agent's screen on the board (`w`, #3281): where it stands, how much of it is read, and how it is drawn. In a wide
//! window it is at the right of the details and the list, which stay where they are. In a narrow one it stands in the
//! place of the details.

use super::top::{self, Plan};
use super::{Nav, View, asker, commits_in_rows, needs, screen};
use crate::ask::popup::Popup;
use crate::chrome::{self, Drawn, Hit};
use crate::data::Pane;
use crate::fit::ROOM_FROM;
use crate::theme::Theme;
use ansi_to_tui::IntoText;
use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// From this width the screen stands beside the list.
const BESIDE: u16 = 150;
/// The rows it takes over the list in a narrow window, where the list has them to give: the agent, 14 rows under an empty
/// one, and the line over the list.
const ROWS: u16 = 17;
/// The rows of the list that it leaves. A list that has no more keeps all of them, and the screen has the rows of the
/// details. In a low window the screen takes all but [`LIST_LOW`].
const LIST: u16 = 6;
pub(super) const LIST_LOW: u16 = 3;
/// From this height it has an empty row under the agent.
const GAP_FROM: u16 = 11;

/// The agent whose screen the board shows, by pane id, the rows and cells of it that are read, and its questions that the
/// board shows itself, so that each stands there once.
#[derive(Clone, Debug, PartialEq)]
pub struct Shot {
    pub id: String,
    pub rows: usize,
    pub cols: usize,
    pub asked: Vec<String>,
}

/// The rows that the list asks for with the agents under the done line hidden, and with them shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Wants {
    shut: u16,
    pub(super) open: u16,
}

impl Wants {
    pub(super) fn of(ps: &[Pane]) -> Wants {
        let [shut, open] = [false, true].map(|done| u16::try_from(super::rows(ps, "", done).len()).unwrap_or(u16::MAX));
        Wants { shut, open }
    }
}

/// How the list stood, to put it back so.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Back {
    pub(super) sel: String,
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

/// What the box under the screen holds.
enum Holds<'a> {
    Message,
    /// the answers of the question the agent asks, and which one each line is of
    Answers(&'a Popup, Vec<(Line<'static>, Option<usize>)>),
    /// why no answer is given in it, or how to get to them
    Says(Vec<Line<'static>>),
}

/// The columns that the border and the margins of the box for an answer take. The first of them is the mark's.
const AROUND: u16 = 6;

/// The rows of the screen that a box under it leaves.
const SCREEN: u16 = 3;

/// The least rows over the list in which a person writes: the agent and an empty row, [`SCREEN`], the box at its highest and
/// the line over the list.
const WRITES: u16 = 2 + SCREEN + 6 + 1;

/// The row the agent has in `at`, the text of its screen under it, and under that the box, which asks for `rows`. A box
/// that nobody writes in goes where it leaves no room for the screen.
fn parts(at: Rect, rows: u16, writes: bool) -> (Rect, Rect, Rect) {
    let over = (1 + u16::from(at.height >= GAP_FROM)).min(at.height);
    let under = at.height - over;
    let rows = match under.saturating_sub(SCREEN) {
        room if room < 3 && !writes => 0,
        // one row of words, and one for what the box says
        room => rows.min(room.max(4)).min(under),
    };
    // an empty row over the box, where the screen has rows to give
    let air = u16::from(rows > 0 && under - rows > 2 * SCREEN);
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
    /// The rows that the list asks for. They are counted when the board opens, and those with the done ones again when `d`
    /// shows them, not at each read.
    pub(super) fn asks(&self, ps: &[Pane]) -> u16 {
        let wants = self.wants.unwrap_or_else(|| Wants::of(ps));
        if self.open() { wants.open } else { wants.shut }
    }

    /// Whether the window around a board of `rows` rows is a low one. A popup is as high as the board needs, so its own rows
    /// tell it only when the window has become too low for it.
    fn low(&self, rows: u16) -> bool {
        let window = match self.popup {
            Some((popup, window)) if rows + 2 >= popup => window,
            _ => rows,
        };
        u32::from(window) < ROOM_FROM
    }

    /// What stands over the list on a board of `area`: the parts of the details, and the rows, the line under them counted.
    /// Both come from the window, from what the list asked for when the board opened, and from `w` and `d`. So an agent
    /// that comes or goes moves nothing, and `w` or a window that is low for a while leaves the list as it was.
    pub(super) fn head(&self, ps: &[Pane], area: Rect) -> (Plan, u16) {
        // the line over the list takes a row of a board that has none free: the screen gives it, not the list
        let says = area.y;
        let area = screen(area);
        let at = chrome::room(area).body;
        let air = !chrome::roomy(area);
        let (left, side) = split(area, self.live);
        let commit = !commits_in_rows(chrome::room(left).body.width);
        let low = self.low(area.height);
        let plan = Plan::of(at.height, self.asks(ps), air, commit);
        let rows = plan.rows();
        if side.is_some() || !self.live {
            return (plan, rows);
        }
        // the agents under the done line don't count, or the list would get shorter when they come
        let list = self.wants.unwrap_or_else(|| Wants::of(ps)).shut;
        let shut = Plan::of(at.height, list, air, commit);
        let over = if shut.whole() && list <= LIST {
            shut.rows()
        } else if low {
            at.height.saturating_sub(LIST_LOW)
        } else {
            (ROWS + u16::from(air)).min(at.height.saturating_sub(LIST))
        };
        (plan, rows.max(over).saturating_sub(says))
    }

    /// The rows over the list, the line under them counted. With the find field open the live screen gives it rows, so that the
    /// list keeps [`LIST_LOW`].
    pub(super) fn over(&self, ps: &[Pane], area: Rect) -> u16 {
        let rows = self.head(ps, area).1;
        if !self.field || !self.live || split(screen(area), true).1.is_some() {
            return rows;
        }
        rows.min(chrome::room(area).body.height.saturating_sub(LIST_LOW + 2))
    }

    pub(super) fn stands(&self) -> Back {
        Back {
            sel: self.sel.clone(),
            top: self.top,
            held: self.held.clone(),
        }
    }

    /// Puts the list back where it stood, but with the selection in sight.
    pub(super) fn stand(&mut self, back: Back, ps: &[Pane]) {
        self.place(ps);
        let rows = self.rows(ps);
        (self.top, self.row) = (back.top, self.find(&rows, ps).unwrap_or(self.row));
        self.held = back.held.filter(|_| back.sel == self.sel);
    }

    /// Where the agent's screen stands on a board of `area`, with the agent's own row. None while it is hidden.
    fn live_at(&self, ps: &[Pane], area: Rect) -> Option<Rect> {
        if !self.live {
            return None;
        }
        let area = screen(area);
        let (_, side) = split(area, true);
        let at = chrome::room(side.unwrap_or(area)).body;
        let (plan, _) = self.head(ps, area);
        let air = u16::from(plan.air).min(at.height);
        let height = if side.is_some() || self.covers(ps, area) {
            at.height
        } else {
            self.over(ps, area).min(at.height).saturating_sub(1)
        };
        Some(Rect {
            y: at.y + air,
            height: height.saturating_sub(air),
            ..at
        })
    }

    /// Whether a person writes a message or an answer.
    pub(super) fn busy(&self) -> bool {
        self.msg.writes().is_some() || self.ask.as_ref().is_some_and(|a| a.on)
    }

    /// Whether the screen and its box have the whole board of `area`, as they do while a person writes in a low window, or
    /// on a board that is low as it has few agents.
    pub(super) fn covers(&self, ps: &[Pane], area: Rect) -> bool {
        let area = screen(area);
        let few = self.low(area.height) || self.head(ps, area).1 < WRITES;
        self.live && self.busy() && few && split(area, true).1.is_none()
    }

    /// The agent whose screen shows: the one a person writes to, else the selected one.
    pub(super) fn watched<'a>(&self, ps: &'a [Pane]) -> Option<&'a Pane> {
        let answers = self.ask.as_ref().filter(|a| a.on).map(|a| a.pane.as_str());
        match self.msg.writes().or(answers) {
            Some(id) => ps.iter().find(|p| p.id == id),
            None => self.pane(ps),
        }
    }

    /// What the box holds under the screen in `at`. `narrow`: the screen stands in the place of the frame with the question.
    fn holds(&self, ps: &[Pane], at: Rect, narrow: bool, th: &Theme) -> Holds<'_> {
        // a question that ended stays while a person is at it
        let Some(p) = self
            .watched(ps)
            .filter(|p| self.msg.writes().is_none() && (needs(p) || self.busy()))
        else {
            return Holds::Message;
        };
        let w = usize::from((at.width + margin(at)).saturating_sub(AROUND));
        let dim = Style::new().fg(th.meta);
        let Some(a) = self.ask.as_ref().filter(|a| a.pane == p.id) else {
            let says = if p.ask.is_some() {
                " It asks something. Enter opens it"
            } else {
                " It asks for your OK. Enter opens it"
            };
            return Holds::Says(vec![Line::styled(says, dim)]);
        };
        let over = 1 + u16::from(at.height >= GAP_FROM);
        let room = usize::from(at.height.saturating_sub(over + SCREEN + 2));
        if let Some(lines) = a.boxed(th, w + 1, narrow).filter(|l| l.len() <= room) {
            return Holds::Answers(a, lines);
        }
        let (asks, how) = match &a.ask.questions[..] {
            [q] if a.ask.plan => (Some(crate::data::words::plan(&q.text)), a.says_how()),
            _ => (p.question.as_ref().map(|q| q.text.clone()), " shows the question and its answers"),
        };
        let asks = asks.map(|q| th.g.trunc(&q, w)).filter(|_| narrow);
        let asks = asks.map(|q| Line::styled(format!(" {q}"), Style::new().fg(th.value)));
        let how = Line::from(vec![Span::styled(" a", Style::new().fg(th.accent)), Span::styled(how, dim)]);
        Holds::Says(asks.into_iter().chain([how]).collect())
    }

    /// Whether the question a person is at stands in the box on a board of `area`, not in a window of its own, and the
    /// columns its own words get there.
    pub(super) fn boxed(&self, ps: &[Pane], area: Rect, th: &Theme) -> Option<usize> {
        self.ask.as_ref().filter(|a| a.on && self.page.is_none())?;
        let at = self.live_at(ps, area)?;
        let narrow = split(screen(area), true).1.is_none();
        let fits = matches!(self.holds(ps, at, narrow, th), Holds::Answers(..));
        fits.then(|| usize::from((at.width + margin(at)).saturating_sub(AROUND)))
    }

    /// Whether the answers of the selected agent's question stand in the box beside the frame that has the question.
    pub(super) fn answers_beside(&self, ps: &[Pane], area: Rect, th: &Theme) -> bool {
        let side = split(screen(area), self.live).1;
        let at = self.live_at(ps, area).filter(|_| side.is_some());
        at.is_some_and(|at| matches!(self.holds(ps, at, false, th), Holds::Answers(..)))
    }

    /// Where the parts of the agent's screen stand on a board of `area`.
    fn live_parts(&self, ps: &[Pane], area: Rect, th: &Theme) -> Option<(Rect, Rect, Rect)> {
        let at = self.live_at(ps, area)?;
        let narrow = split(screen(area), true).1.is_none();
        let rows = match self.holds(ps, at, narrow, th) {
            Holds::Message => self.msg.rows(at.width + margin(at), self.watched(ps), th),
            Holds::Answers(_, lines) => lines.len() as u16 + 2,
            Holds::Says(lines) => lines.len() as u16 + 2,
        };
        Some(parts(at, rows, self.busy()))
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
            asked: self
                .ask
                .iter()
                .filter(|a| a.pane == p.id && !a.ask.plan)
                .flat_map(|a| a.ask.questions.iter().map(|q| q.text.clone()))
                .collect(),
        })
    }

    /// `w`: shows or hides the agent's screen. Hidden, the list stands as it did before, but with the selection in sight.
    pub fn toggle_live(&mut self, ps: &[Pane]) {
        self.live = !self.live;
        if self.live {
            self.back = Some(self.stands());
        } else if let Some(back) = self.back.take() {
            self.stand(back, ps);
        }
        self.settle_again(ps);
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
        let at = nav.live_at(v.panes, area).unwrap_or_default();
        match nav.holds(v.panes, at, side.is_none(), th) {
            Holds::Message => nav.msg.draw(f, below, p, th),
            Holds::Answers(a, lines) => {
                let rows = answer_box(f, below, p, lines.iter().map(|l| l.0.clone()).collect(), th);
                for (row, (_, i)) in rows.rows().zip(&lines) {
                    if let Some(i) = i.filter(|_| a.on && !v.lost) {
                        drawn.add(row, Hit::Answer(i));
                    }
                }
            }
            Holds::Says(lines) => {
                answer_box(f, below, p, lines, th);
            }
        }
        if !nav.busy() && !v.lost {
            drawn.add(below, Hit::Key(KeyCode::Tab.into()));
        }
    }
    let Some(p) = p else { return };
    let word = side.map(|_| "Live");
    f.render_widget(top::first(p, v.panes, nav.clock, usize::from(who.width), word, th).0, who);
    let pv = v
        .panes
        .iter()
        .position(|o| o.id == p.id)
        .and_then(|i| v.pvs.get(i))
        .map(|o| o.as_deref());
    let rows = screen_lines(pv, usize::from(text.height), usize::from(text.width), true, th);
    f.render_widget(Paragraph::new(rows), text);
}

/// Draws the box for the answer to agent `p` in `at`, and says where its lines stand.
fn answer_box(f: &mut Frame, at: Rect, p: Option<&Pane>, lines: Vec<Line<'static>>, th: &Theme) -> Rect {
    // a question that ended waits for nobody
    let color = Style::new().fg(if p.is_some_and(needs) { th.needs } else { th.accent });
    let title = format!(" Answer {} ", p.map(asker).unwrap_or_default());
    let title = th.g.trunc(&title, usize::from(at.width.saturating_sub(4)));
    let block = Block::bordered()
        .border_set(th.g.round)
        .border_style(color)
        .title(Line::styled(title, color.add_modifier(Modifier::BOLD)));
    let inner = block.inner(at);
    let text = Rect {
        x: inner.x + 1,
        width: inner.width.saturating_sub(AROUND - 3),
        ..inner
    };
    f.render_widget(block, at);
    f.render_widget(Paragraph::new(lines), text);
    text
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
