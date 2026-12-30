//! The button row (#3117): one button lit, and under the row a line that says what the lit one
//! does, what it sends and what it costs. A screen brings its buttons and keeps which one is lit.
use crate::panel::view::many;
use crate::theme::Theme;
use crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

/// The rows that a longer text keeps before the buttons get theirs: half of what 80x24 leaves it.
pub const TEXT: usize = 8;

/// An Enter is a new press only after this long without one. A held key first repeats after 660 ms
/// under X11's default, and tmux tells a repeat from a press by nothing else.
const QUIET_MS: u64 = 750;

/// The last words of a paid button's line.
pub const COST: &str = "One paid call.";
/// The same where Claude may ask with no questions left, as the panel then asks once more by itself.
pub const COST_TWO: &str = "One paid call, or two if Claude still asks.";

/// The same for an answer that waits for the others of its batch.
pub const FREE: &str = "Nothing is sent yet.";

/// The safe answer where the screen asks.
pub const NO: &str = "No, go back";
/// The button that leaves a screen that asks nothing.
pub const BACK: &str = "Go back";

pub struct Button<A> {
    pub act: A,
    pub name: &'static str,
    /// What it is set to now, for a setting in a list.
    pub now: String,
    pub line: String,
    /// The same in few words, for a window with no room for all of `line`. Empty: `line` is cut.
    pub short: String,
    /// It pays, or something may run at once: a tap on it while it is not lit only lights it, so its line
    /// is read first, and a low window keeps that line.
    pub twice: bool,
    /// It opens a list, which a mark after its name says.
    pub opens: bool,
    /// A row of the list under the buttons, where there is room for it. These come last.
    pub row: bool,
}

/// Two halves of a double tap come within this long.
pub const TAP_GUARD_MS: u64 = 300;

/// When a loop's screens take an Enter or a tap, all times in the loop's milliseconds. None takes one
/// that came too soon after the screen was drawn: it was pressed for the screen before. `S` is what a
/// screen shows that an Enter must not answer unread. A loop
/// - calls [`Wait::frame`] with the time straight after each draw, before anything slow,
/// - asks `backend::wake_unread` before each poll, polls for [`Wait::looks_for`], and calls
///   [`Wait::no_input`] when the poll found nothing, or has [`panel::input`](crate::panel::input) do this,
/// - asks [`Wait::takes_enter`] before an Enter, or another key that starts a paid call, and
///   [`Wait::press`] about each tap, and
/// - calls [`Wait::typed`] after text went into a box on screen, and after nothing else.
///
/// A loop that leaves out `frame`, `takes_enter` or `press` has no protection, and nothing shows it.
pub struct Wait<S> {
    /// What the last frame showed.
    seen: Option<S>,
    /// Since when there was no Enter: from the frame that first drew this screen, or the last Enter
    /// that came too soon. `None` once the wait is over, or text went into the box on screen.
    since: Option<u64>,
    /// The screen after text went into its box: a frame that shows it starts no wait.
    typed_in: Option<S>,
    /// When the tap guard ends. `None` once it is over.
    taps_at: Option<u64>,
    /// Which rows the last list had.
    rows: Option<u64>,
}

impl<S> Default for Wait<S> {
    fn default() -> Self {
        Self {
            seen: None,
            since: None,
            typed_in: None,
            taps_at: None,
            rows: None,
        }
    }
}

impl<S: PartialEq> Wait<S> {
    /// A frame drawn at `now` that shows `shown`. The first one of all guards taps for `first` ms.
    pub fn frame(&mut self, shown: S, now: u64, first: u64) {
        let shown = Some(shown);
        if shown != self.seen {
            let guard = if self.seen.is_none() { first } else { TAP_GUARD_MS };
            self.since = (shown != self.typed_in).then_some(now);
            (self.seen, self.taps_at) = (shown, Some(now + guard));
        }
        self.typed_in = None;
    }

    /// A frame drawn at `now` whose list has the rows `list`. When they are others than before, the second half of a
    /// double tap is not meant for them. An Enter is, as after a word that was typed to find one.
    pub fn list(&mut self, list: Option<u64>, now: u64) {
        let Some(rows) = list else { return };
        if self.rows.replace(rows).is_some_and(|was| was != rows) {
            self.guard_taps(now);
        }
    }

    /// Whether an Enter at `now` is a new press. One held down keeps coming, so each that is not
    /// starts the wait again.
    pub fn takes_enter(&mut self, now: u64) -> bool {
        self.since = self.since.map(|at| at.max(now));
        self.since.is_none()
    }

    pub fn takes_tap(&self) -> bool {
        self.taps_at.is_none()
    }

    /// Text went into the box on screen, which now shows `shown`: its Enter is meant for it.
    pub fn typed(&mut self, shown: S) {
        (self.since, self.typed_in) = (None, Some(shown));
    }

    /// No Enter is a new press for a while from `now` on.
    pub fn start(&mut self, now: u64) {
        self.since = self.since.max(Some(now));
    }

    /// The next Enter is a new press.
    pub fn end(&mut self) {
        self.since = None;
    }

    /// Whether an Enter would be a new press.
    pub fn over(&self) -> bool {
        self.since.is_none()
    }

    /// Whether a press at `now` is taken. One in the wait is not, and starts it again, wherever it lands. So does one
    /// that is taken on a part that acts, as `acts` says: a burst of presses there counts as one.
    pub fn press(&mut self, now: u64, acts: bool) -> bool {
        let first = self.takes_tap();
        if acts || !first {
            self.guard_taps(now);
        }
        first
    }

    /// The second half of a double tap at `now` is not taken.
    pub fn guard_taps(&mut self, now: u64) {
        self.taps_at = Some(now + TAP_GUARD_MS);
    }

    /// How long the loop still looks for input before the next wait can end. `None`: none runs.
    pub fn looks_for(&self, now: u64) -> Option<u64> {
        let enter = self.since.map(|at| quiet_in(at, now));
        let tap = self.taps_at.map(|at| at.saturating_sub(now));
        enter.into_iter().chain(tap).min()
    }

    /// The loop looked at `now` and found no input. Only this ends a wait by time: what came too soon
    /// may be read late, by a loop that was stopped or on a slow disk. `unread`: there is some all the
    /// same, which may be an Enter or a tap, so both waits start again.
    pub fn no_input(&mut self, now: u64, unread: bool) {
        if unread {
            (self.since, self.taps_at) = (Some(now), Some(now + TAP_GUARD_MS));
        }
        self.since = self.since.filter(|&at| quiet_in(at, now) > 0);
        self.taps_at = self.taps_at.filter(|&at| at > now);
    }
}

/// How long until an Enter is a new press, `since` being when the wait began.
fn quiet_in(since: u64, now: u64) -> u64 {
    QUIET_MS.saturating_sub(now.saturating_sub(since))
}

/// The lit one of `n` after a Tab or `→`, or a Shift+Tab or `←`, or `None` for any other key.
pub fn moved(code: KeyCode, lit: usize, n: usize) -> Option<usize> {
    match code {
        KeyCode::Tab | KeyCode::Right => Some((lit + 1) % n),
        KeyCode::BackTab | KeyCode::Left => Some((lit + n - 1) % n),
        _ => None,
    }
}

/// How much wider than its name a button of one row is, and the columns between two.
const SLIM: (usize, usize) = (4, 2);

/// The buttons in columns for `w`: how wide each is, and the columns between two. As many columns as
/// fit, `gap` apart, or closer when that saves a row. A button is `extra` wider than its name.
fn columns(names: &[String], extra: usize, gap: usize, w: usize) -> (Vec<usize>, usize) {
    for n in (1..=names.len()).rev() {
        let wide: Vec<usize> = (0..n)
            .map(|c| extra + names.iter().skip(c).step_by(n).map(|x| x.width()).max().unwrap_or(0))
            .collect();
        if let Some(g) = (1..=gap).rev().find(|g| wide.iter().sum::<usize>() + g * (n - 1) <= w) {
            return (wide, g);
        }
    }
    (vec![w], 0)
}

/// The first buttons of a row, with no limit on their rows.
struct Shape {
    wide: Vec<usize>,
    gap: usize,
    /// A button's rows: three for a box, else one.
    high: usize,
    /// With the line under them, an empty row before each, and the list if there is one.
    rows: usize,
}

/// A row of buttons as it is at a width, before anything is known of the window's rows.
pub struct Row {
    w: usize,
    names: Vec<String>,
    /// The longest line's rows, so that no button moves or changes its form with the light.
    long: usize,
    /// How many are buttons in every window. The others are a list where there is room for one.
    own: usize,
    listed: Option<Shape>,
    whole: Option<Shape>,
}

/// The rows of a list of `n` buttons: an empty one and its heading are over it.
fn list_rows(n: usize) -> usize {
    if n > 0 { n + 2 } else { 0 }
}

fn said<A>(th: &Theme, b: &Button<A>, w: usize) -> Vec<Line<'static>> {
    many(&b.line, w, "", Style::new().fg(th.meta))
}

/// What the buttons `all` take at the width `w`. [`place`] puts them into a window. `touch`: they are boxes, for a finger.
pub fn measure<A>(th: &Theme, all: &[Button<A>], w: usize, touch: bool) -> Row {
    let name = |b: &Button<A>| {
        if b.opens {
            format!("{} {}", b.name, th.g.opens)
        } else {
            b.name.to_string()
        }
    };
    let names: Vec<String> = all.iter().map(name).collect();
    let long = all.iter().map(|b| said(th, b, w).len()).max().unwrap_or(0);
    let own = all.iter().take_while(|b| !b.row).count();
    let (extra, gap, high) = if touch { (6, 3, 3) } else { (SLIM.0, SLIM.1, 1) };
    let shape = |n: usize| {
        let (wide, gap) = columns(&names[..n], extra, gap, w);
        let rows = high * n.div_ceil(wide.len()) + long + 2 + list_rows(all.len() - n);
        names[..n]
            .iter()
            .all(|n| n.width() + extra <= w)
            .then_some(Shape { wide, gap, high, rows })
    };
    Row {
        w,
        long,
        own,
        listed: if own < all.len() { shape(own) } else { None },
        whole: shape(all.len()),
        names,
    }
}

impl Row {
    /// The fewest rows that hold all buttons and the whole line: each button one row high, an empty row before them.
    pub fn least(&self) -> usize {
        let cols = columns(&self.names, SLIM.0, SLIM.1, self.w).0.len();
        self.names.len().div_ceil(cols) + self.long + 1
    }

    /// The rows the buttons take with room for all, whichever of them is lit. None when a name is cut at this width.
    pub fn rows(&self) -> Option<usize> {
        self.listed.as_ref().or(self.whole.as_ref()).map(|b| b.rows)
    }
}

/// The buttons `all`, measured as `m`, then what the lit one does, in a window with `room` rows for them and
/// for a text of `text` rows. Returns the rows and where each button is.
///
/// All of it stands under the text when it fits there, of which [`TEXT`] rows are enough. With less
/// room a box becomes a button of one row. Then the empty rows go first, then the line is cut, then
/// the buttons away from the lit one: the lit one and a row of its line stay from two rows on. A paid
/// button's line comes before the other buttons, and a line that ends with the cost keeps it.
///
/// Those that are rows are a list under the line when all of it fits, and buttons like the others
/// when it does not, so the lit one is on the screen at every size.
///
/// With `lit` past the last one none is lit, and the line is the first one's.
pub fn place<A>(th: &Theme, all: &[Button<A>], lit: usize, m: &Row, text: usize, room: usize) -> (Vec<Line<'static>>, Vec<(Rect, usize)>) {
    let Some(on) = all.get(lit).or(all.first()) else {
        return (vec![], vec![]);
    };
    let Row {
        w, ref names, long, own, ..
    } = *m;
    let free = room.saturating_sub(text.min(TEXT));
    let fits = |b: &&Shape| b.rows <= free;
    let listed = m.listed.as_ref().filter(fits);
    let list = listed.is_some();
    let (n, under) = if list { (own, list_rows(all.len() - own)) } else { (all.len(), 0) };
    let shape = listed.or(m.whole.as_ref().filter(fits));
    let (room, free) = (room - under, free - under);
    let whole = shape.is_some();
    let (wide, gap) = shape.map_or_else(|| columns(names, SLIM.0, SLIM.1, w), |b| (b.wide.clone(), b.gap));
    let cols = wide.len();
    let bands = n.div_ceil(cols);
    let high = shape.map_or(1, |b| b.high);
    // one empty row before the line, one before the buttons, then those between two rows of buttons
    let spare = free.saturating_sub(bands * high + long);
    let apart = usize::from(!whole && spare > bands);

    let mut said = said(th, on, w);
    let half = room / 2;
    let most = if on.twice { half.max(room.saturating_sub(1).min(7)) } else { half };
    let most = most.max(free).max(2);
    let words = if on.twice { said.len() } else { 1 };
    let shown = if whole {
        bands
    } else {
        bands.min(most.saturating_sub(words).max(1))
    };
    let first = (lit.min(n - 1) / cols + 1).saturating_sub(shown);

    let (mut rows, mut at): (Vec<Line<'static>>, Vec<(Rect, usize)>) = (vec![], vec![]);
    if spare > 1 {
        rows.push(Line::default());
    }
    for band in first..first + shown {
        if band > first && apart > 0 {
            rows.push(Line::default());
        }
        let y = rows.len();
        rows.resize(y + high, Line::default());
        for (c, i) in (band * cols..n.min((band + 1) * cols)).enumerate() {
            let x = rows[y].width() + if c > 0 { gap } else { 0 };
            rows[y..]
                .iter_mut()
                .filter(|_| c > 0)
                .for_each(|l| l.spans.push(Span::raw(" ".repeat(gap))));
            at.push((Rect::new(x as u16, y as u16, wide[c] as u16, high as u16), i));
            cell(th, &mut rows[y..], &names[i], wide[c], i == lit);
        }
    }
    if spare > 0 {
        rows.push(Line::default());
    }
    let most = most.max(rows.len() + 1);
    let room = most - rows.len();
    if said.len() > room && !on.short.is_empty() {
        said = many(&on.short, w, "", Style::new().fg(th.meta));
    }
    let cost = [COST, COST_TWO].into_iter().find(|c| on.line.ends_with(c));
    if let Some(cost) = cost.filter(|_| said.len() > room) {
        let cost = many(&format!("{} {cost}", th.g.ellipsis), w, "", Style::new().fg(th.meta));
        said.truncate(room.saturating_sub(cost.len()));
        said.extend(cost);
    } else if said.len() > room {
        said.truncate(room);
        if let Some(l) = said.last_mut() {
            l.spans.push(Span::raw(th.g.ellipsis));
            let t: String = l.spans.iter().map(|s| s.content.as_ref()).collect();
            *l = Line::styled(th.g.trunc(&t, w), l.spans[0].style);
        }
    }
    let end = rows.len() + long;
    rows.extend(said);
    if list {
        rows.resize(end + 1, Line::default());
        rows.push(Line::styled("Or start from", Style::new().fg(th.label)));
        let name = names[own..].iter().map(|n| n.width()).max().unwrap_or(0);
        for (i, b) in all.iter().enumerate().skip(own) {
            let (mark, st, note) = if i == lit {
                (th.lit_mark(), th.lit(), th.lit())
            } else {
                (" ", Style::new().fg(th.value), Style::new().fg(th.meta))
            };
            let head = format!("{mark} {:<name$}   ", names[i]);
            let left = w.saturating_sub(head.width());
            // of a note with no room only its count is left
            let count = |s: &str| s.split(' ').next().filter(|n| n.parse::<usize>().is_ok()).unwrap_or("").to_string();
            let now = if b.now.width() > left { count(&b.now) } else { b.now.clone() };
            let now = th.g.trunc(&format!("{now:<left$}"), left);
            at.push((Rect::new(0, rows.len() as u16, w as u16, 1), i));
            rows.push(Line::from(vec![Span::styled(head, st), Span::styled(now, note)]));
        }
    }
    (rows, at)
}

/// What `on` does, for a screen whose buttons are rows of its text: it is on the screen when they
/// scroll, and in few words where the whole would take more than a third of a small window.
pub fn under<A>(th: &Theme, on: &Button<A>, w: usize, text: usize, room: usize) -> Vec<Line<'static>> {
    let line = |t: &str| many(t, w, "", Style::new().fg(th.meta));
    let mut said = line(&on.line);
    if text + said.len() < room {
        said.insert(0, Line::default());
    } else if said.len() > room / 3 {
        said = line(&on.short);
    }
    said
}

/// One button `w` wide at the end of `rows`: three rows make a box, for a finger. Only the lit one
/// is filled, and marked where no colour can show it. The mark has its room in each, so no width changes
/// with the light.
pub fn cell(th: &Theme, rows: &mut [Line<'static>], name: &str, w: usize, lit: bool) {
    let mark = if lit { th.lit_mark() } else { " " };
    if let [top, mid, low] = rows {
        let (g, inner) = (&th.g.round, w - 2);
        let frame = Style::new().fg(if lit { th.accent } else { th.faint });
        let st = if lit { th.lit() } else { Style::new().fg(th.value) };
        let text = if lit { format!(" {mark} {name} ") } else { format!("  {name}  ") };
        let edge = |l: &str, m: &str, r: &str| Span::styled(format!("{l}{}{r}", m.repeat(inner)), frame);
        top.spans.push(edge(g.top_left, g.horizontal_top, g.top_right));
        mid.spans.push(Span::styled(g.vertical_left, frame));
        mid.spans.push(Span::styled(format!("{text:<inner$}"), st));
        mid.spans.push(Span::styled(g.vertical_right, frame));
        low.spans.push(edge(g.bottom_left, g.horizontal_bottom, g.bottom_right));
    } else if let [row] = rows {
        // with no colour a button that is not lit has brackets
        let bare = !lit && th.faint == Color::Reset;
        let (l, r) = if bare { ("[", "]") } else { (mark, " ") };
        let (n, st) = (w.saturating_sub(SLIM.0), if lit { th.lit() } else { Style::new().fg(th.value) });
        let name = th.g.trunc(name, n);
        row.spans.push(Span::styled(format!("{l} {name:<n$} {r}"), st));
    }
}
