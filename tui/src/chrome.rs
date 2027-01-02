//! The chrome the board and the panel share (D14): the footer's hints, the
//! full-popup `?` help, the "too small" card, and the question view with its option
//! tiles (#1516). Callers bring their own key tables.
use crate::backend;
use crate::buttons::{TAP_GUARD_MS, Wait};
use crate::data::State;
pub(crate) use crate::panel::view::wrap;
use crate::panel::view::{many, plain, styled};
use crate::theme::{Glyphs, Theme};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::backend::Backend;
use ratatui::layout::{Constraint, Layout, Rect, Size};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use ratatui::{Frame, Terminal};
use std::io;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use unicode_width::UnicodeWidthStr;

/// What a hint gives way by when a key line is too long, the lowest first: Enter's own act stays longest, then the
/// key of the help, where all the others stand, then the way out, then the key that fits the agent, an answer or `seen`, then the board's live screen, which a tap hides.
fn rank((k, does): &(String, String)) -> u8 {
    match k.as_str() {
        "Enter" => 5,
        "?" | "F1" => 4,
        _ if k == "q" || k.starts_with("esc") => 3,
        "a" if does == "answer" => 2,
        "s" if does == "seen" => 2,
        "w" => 1,
        _ => 0,
    }
}

/// Takes out the last hint of the lowest [`rank`].
fn drop_one(ps: &mut Vec<(String, String)>) {
    if let Some(i) = (0..ps.len()).rev().min_by_key(|&i| rank(&ps[i])) {
        ps.remove(i);
    }
}

/// Drawn as ` k v` hints `gap` apart with a space at each end. One without a key is its words alone.
fn width(ps: &[(String, String)], gap: usize) -> usize {
    let n = ps.len();
    2 + ps
        .iter()
        .map(|(k, v)| k.width() + usize::from(!k.is_empty()) + v.width())
        .sum::<usize>()
        + gap * n.saturating_sub(1)
}

/// The hints that fit `w`, whole: half a hint is unreadable.
pub fn fit(mut ps: Vec<(String, String)>, w: usize, gap: usize) -> Vec<(String, String)> {
    while ps.len() > 1 && width(&ps, gap) > w {
        drop_one(&mut ps);
    }
    ps
}

/// Hints and help rows, owned.
pub fn pairs(ps: &[(&str, &str)]) -> Vec<(String, String)> {
    ps.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// Whether all of `hints` fit a key line of `w` columns.
pub fn hints_fit(hints: &[(&str, &str)], w: usize) -> bool {
    width(&pairs(hints), GAP) <= w + 2
}

/// Hints of [`Shell`] stand this far apart, a key and its verb by one space.
const GAP: usize = 2;
/// From this height a frame has an empty row under its title and one over its key line, and from
/// this width two columns at each side.
const ROOMY: (u16, u16) = (50, 30);

/// What a tap on a part of a screen means.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    /// a hint: its key
    Key(KeyEvent),
    /// a row of a list, counted in those shown
    Row(usize),
    /// an answer of a question, which may end something
    Answer(usize),
}

/// What a frame drew that takes a tap, and where. Only the code that draws a part adds it here, and nothing else
/// says what is under a tap.
#[derive(Default)]
pub struct Drawn {
    parts: Vec<(Rect, Hit)>,
    /// which rows its list has, those out of sight too, as a hash of their keys, or on the board and in the
    /// question window where they are. None for a frame with no list.
    pub list: Option<u64>,
}

impl Drawn {
    pub fn add(&mut self, at: Rect, hit: Hit) {
        self.parts.push((at, hit));
    }

    /// [`Drawn::add`] of what stands over the parts drawn before it.
    pub fn cover(&mut self, at: Rect, hit: Hit) {
        self.parts.insert(0, (at, hit));
    }

    /// The hints, each with its key.
    pub fn keys(&self) -> impl Iterator<Item = (Rect, KeyEvent)> {
        self.parts.iter().filter_map(|(at, hit)| match hit {
            Hit::Key(k) => Some((*at, *k)),
            Hit::Row(_) | Hit::Answer(_) => None,
        })
    }

    /// What `m` taps: a left press with no key held, as one with Shift, Ctrl or Alt is meant for the terminal.
    pub fn at(&self, m: &MouseEvent) -> Option<Hit> {
        let press = m.kind == MouseEventKind::Down(MouseButton::Left) && m.modifiers.is_empty();
        let on = |r: &Rect| press && r.contains((m.column, m.row).into());
        self.parts.iter().find(|(r, _)| on(r)).map(|(_, hit)| *hit)
    }

    /// Draws a hint in `at`, as much as fits, and says how wide it is.
    fn hint(&mut self, f: &mut Frame, at: Rect, th: &Theme, k: &str, v: &str) -> u16 {
        let text = Line::from(vec![
            Span::styled(k.to_string(), Style::new().fg(th.accent)),
            Span::styled(format!("{}{v}", if k.is_empty() { "" } else { " " }), Style::new().fg(th.meta)),
        ]);
        let wide = text.width() as u16;
        let at = Rect {
            width: at.width.min(wide),
            ..at
        };
        f.render_widget(text, at);
        if let Some(k) = pressed(&th.g, k) {
            self.add(at, Hit::Key(k));
        }
        wide
    }
}

/// The key line of tablet mode: a `[ verb ]` for a finger per hint that names one key, wrapped to `w`, and where each
/// is from the top left of the rows.
pub fn chips(th: &Theme, hints: &[(String, String)], w: usize) -> (Vec<Line<'static>>, Vec<(Rect, KeyEvent)>) {
    let mut rows: Vec<Line> = vec![];
    let mut taps = vec![];
    for (k, v) in hints {
        // a digit's answer and what Enter does have a place of their own to tap
        let key = pressed(&th.g, k).filter(|_| !(k == "Enter" || k.starts_with(|c: char| c.is_ascii_digit())));
        let Some(key) = key else { continue };
        let chip = format!("[ {} ]", th.g.trunc(v, w.saturating_sub(4)));
        let wide = chip.width();
        if rows.last().is_none_or(|r| r.width() + 1 + wide > w) {
            rows.push(Line::default());
        }
        let y = rows.len() - 1;
        let row = &mut rows[y];
        if row.width() > 0 {
            row.push_span(" ");
        }
        taps.push((Rect::new(row.width() as u16, y as u16, wide as u16, 1), key));
        row.push_span(Span::styled(chip, Style::new().fg(th.accent)));
    }
    (rows, taps)
}

/// Whether the key line of `w` columns has room for `count` beside `used` columns of keys.
pub fn counts(used: usize, count: &str, w: usize) -> bool {
    used + GAP + count.width() <= w
}

/// The key that a hint names. None for one that names several, as the arrows or `1-9`.
pub fn pressed(g: &Glyphs, k: &str) -> Option<KeyEvent> {
    let one = |s: &str| s.chars().next().filter(|c| c.is_ascii_graphic() && s.len() == 1);
    let (held, k) = match (k.strip_prefix("alt-"), k.strip_prefix('^')) {
        (Some(k), _) => (KeyModifiers::ALT, k.to_string()),
        (_, Some(k)) => (KeyModifiers::CONTROL, k.to_lowercase()),
        _ => (KeyModifiers::NONE, k.to_string()),
    };
    let code = match k.as_str() {
        "Enter" => KeyCode::Enter,
        "esc" => KeyCode::Esc,
        "space" => KeyCode::Char(' '),
        k if k == g.key_tab => KeyCode::Tab,
        k if k == g.key_bksp => KeyCode::Backspace,
        k if k == g.key_left => KeyCode::Left,
        k if k == g.key_right => KeyCode::Right,
        k => match k.strip_prefix('F').and_then(|n| n.parse().ok()) {
            Some(n) => KeyCode::F(n),
            None => KeyCode::Char(one(k)?),
        },
    };
    Some(KeyEvent::new(code, held))
}

/// What a person did, as [`Taps::next`] gives it to a screen.
pub enum Input {
    /// a key, or a tap on its hint
    Key(KeyEvent),
    /// a tap on this row: [`crate::pick::Pick::tap`] says whether it chooses it
    Row(usize),
    /// a tap on this answer: the first one lights it, and the next one gives it
    Answer(usize),
    /// text pasted, for a screen that turned that on
    Paste(String),
    /// anything else of the mouse
    Mouse(MouseEvent),
    /// nothing to do but to draw again: the window changed, or a tap came too soon
    Nothing,
}

/// A screen's draw and its input. A tap is judged by the last frame that was drawn, and does nothing when the window
/// has another size by then. Taps in a burst count as one on
/// a hint or an answer, as these may end something: a tap on one starts [`TAP_GUARD_MS`] in which no hint and no
/// answer takes another, and so do hints that just changed. Each press that falls into that time starts it again,
/// wherever it lands. A row of a list takes both halves of a double tap, which goes there.
///
/// When a question's rows come or go, the rest of a double tap or a double Enter was meant for the screen before: no
/// row of a list and no Enter is taken until it is over. Rows that became others take no tap for that time either.
pub struct Taps {
    drawn: Drawn,
    /// the window's size as it was drawn last
    size: Size,
    tapped: bool,
    wait: Wait<Vec<(Rect, KeyEvent)>>,
    /// a question's rows were drawn last
    asks: bool,
    asked: Wait<()>,
    born: Instant,
}

impl Default for Taps {
    fn default() -> Self {
        Self {
            drawn: Drawn::default(),
            size: Size::default(),
            tapped: false,
            wait: Wait::default(),
            asks: false,
            asked: Wait::default(),
            born: Instant::now(),
        }
    }
}

impl Taps {
    fn ms(&self) -> u64 {
        self.born.elapsed().as_millis() as u64
    }

    pub fn draw<B: Backend>(&mut self, t: &mut Terminal<B>, one: impl FnOnce(&mut Frame) -> Drawn) -> Result<(), B::Error> {
        t.draw(|f| {
            self.size = f.area().as_size();
            self.drawn = one(f);
        })?;
        let hints = self.drawn.keys().collect();
        self.wait.frame(hints, self.ms(), TAP_GUARD_MS);
        // only taps wait here
        self.wait.end();
        self.asked.list(self.drawn.list, self.ms());
        let asks = self.drawn.parts.iter().any(|(_, hit)| matches!(hit, Hit::Answer(_)));
        if std::mem::replace(&mut self.asks, asks) != asks {
            let now = self.ms();
            self.asked.start(now);
            self.asked.guard_taps(now);
        }
        Ok(())
    }

    /// A letter or a number went to the question on screen, so the next Enter is meant for it.
    pub fn chose(&mut self) {
        self.asked.end();
    }

    /// Whether the key that came last was a tap on its hint.
    pub fn tapped(&self) -> bool {
        self.tapped
    }

    /// What came next, or None when nothing did for `most`.
    pub fn next(&mut self, most: Option<Duration>) -> io::Result<Option<Input>> {
        match self.read(most) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(Some(Input::Nothing)),
            said => said,
        }
    }

    fn read(&mut self, most: Option<Duration>) -> io::Result<Option<Input>> {
        self.tapped = false;
        let end = most.map(|m| Instant::now() + m);
        loop {
            let left = end.map(|e| e.saturating_duration_since(Instant::now()));
            let now = self.ms();
            let guards = [self.wait.looks_for(now), self.asked.looks_for(now)];
            let guards = guards.into_iter().flatten().map(Duration::from_millis);
            let Some(wait) = left.into_iter().chain(guards).min() else { break };
            let unread = backend::wake_unread();
            if event::poll(wait)? {
                break;
            }
            self.wait.no_input(self.ms(), unread);
            self.asked.no_input(self.ms(), unread);
            if left == Some(wait) {
                return Ok(None);
            }
        }
        Ok(Some(match backend::read()? {
            Event::Key(k) if k.code == KeyCode::Enter && !self.asked.takes_enter(self.ms()) => Input::Nothing,
            Event::Key(k) if k.kind != KeyEventKind::Release => Input::Key(k),
            Event::Paste(s) => Input::Paste(s),
            Event::Mouse(m) => {
                let hit = self.drawn.at(&m);
                let acts = matches!(hit, Some(Hit::Key(_) | Hit::Answer(_)));
                let press = matches!(m.kind, MouseEventKind::Down(_));
                let first = press && self.wait.press(self.ms(), acts);
                let on_row = press && self.asked.press(self.ms(), false);
                // the window has another size since, as when a phone's keyboard opens: its rows stand elsewhere by now
                let moved = crossterm::terminal::size().is_ok_and(|now| self.size != now.into());
                match hit {
                    Some(_) if moved => Input::Nothing,
                    Some(Hit::Row(i)) if on_row => Input::Row(i),
                    Some(Hit::Key(k)) if first => {
                        self.tapped = true;
                        Input::Key(k)
                    }
                    Some(Hit::Answer(i)) if first => Input::Answer(i),
                    Some(_) => Input::Nothing,
                    None => Input::Mouse(m),
                }
            }
            _ => Input::Nothing,
        }))
    }
}

/// Where the parts of a screen stand. Its drawing and its scrolling take them from here.
#[derive(Clone, Copy)]
pub struct Areas {
    pub first: Rect,
    pub body: Rect,
    pub keys: Rect,
}

/// Whether the border around the panel names its view, which `cockpit-panel` says. Read-only the panel writes no title there.
pub fn named() -> bool {
    !crate::data::readonly() && std::env::var("COCKPIT_NAMED").as_deref() == Ok("1")
}

/// Whether a border around this program says the view's name, a popup's or the panel's.
fn bordered() -> bool {
    popup().is_some() || named()
}

/// Between a view's name and its fact.
const FACT_GAP: &str = "  ";

/// The client whose popup this program runs in, when cockpit opened it (`popup_open`): its border names the view
/// ([`name_border`]), and no first row says it again.
pub fn popup() -> Option<String> {
    std::env::var("COCKPIT_POPUP_CLIENT").ok().filter(|c| !c.is_empty())
}

/// How a screen that holds its fact says what it is.
pub type Kind = fn(&str) -> Fact<'_>;

/// The dim part of a title, by how it is cut where it is too long.
#[derive(Clone, Copy, Debug)]
pub enum Fact<'a> {
    /// A name or some words, which are known by their start. The end that [`ends`] finds stays.
    Name(&'a str),
    /// A folder or a branch, which keeps both ends.
    Place(&'a str),
}

impl Fact<'_> {
    pub const NONE: Fact<'static> = Fact::Name("");

    fn cut(self, g: &Glyphs, w: usize) -> String {
        let text = match self {
            Fact::Place(s) => return g.trunc_middle(&crate::pick::clean(s), w),
            Fact::Name(s) => crate::pick::clean(s),
        };
        match ends(&text) {
            (name, end) if text.width() > w && end.width() < w => g.trunc(name, w - end.width()) + end,
            _ => g.trunc(&text, w),
        }
    }
}

/// The most cells of an end that stays. The panel's border has 12 or more for its fact (`@cockpit_panel_dim`).
const END_MAX: usize = 10;

/// `text` of a [`Fact::Name`] and its end that a cut keeps: a window's number, as in `shop:0`, or the program that
/// runs in a pane, as in `for build (zsh)`. The end is empty when there is none, or a long one.
pub fn ends(text: &str) -> (&str, &str) {
    let window = text.rfind(':').filter(|i| text[i + 1..].parse::<u32>().is_ok());
    let program = || text.rfind(" (").filter(|_| text.ends_with(')'));
    let at = window.or_else(program).filter(|&i| text[i..].width() <= END_MAX);
    text.split_at(at.unwrap_or(text.len()))
}

/// `name` and `fact` as a border of `w` cells has room for them, each as text.
pub fn title_parts(g: &Glyphs, w: usize, name: &str, fact: Fact<'_>) -> (String, String) {
    let name = g.trunc(&crate::pick::clean(name), w);
    let fact = fact.cut(g, w.saturating_sub(name.width() + FACT_GAP.len()));
    (name, fact)
}

/// `name` in bold and then `fact`, dim, as the title of a popup's border, in `w` cells.
pub fn title(g: &Glyphs, w: usize, name: &str, fact: Fact<'_>) -> String {
    let (name, fact) = title_parts(g, w, name, fact);
    let mut t = format!(" #{{E:@cockpit_popup_name}}{}#[nobold]", name.replace('#', "##"));
    if !fact.is_empty() {
        t += &format!("{FACT_GAP}#{{E:@cockpit_popup_fact}}{}", fact.replace('#', "##"));
    }
    t + " "
}

/// The last title that was written to the border, and whether tmux did not take it.
static SAID: Mutex<(String, bool)> = Mutex::new((String::new(), false));

/// Whether tmux did not take the last title. The next frame writes it again, so ask once tmux answers.
pub fn border_missed() -> bool {
    let mut last = SAID.lock().unwrap_or_else(PoisonError::into_inner);
    let missed = last.1;
    if missed {
        *last = Default::default();
    }
    missed
}

/// Names the open view in the border of the popup around this program, `area` its inside. tmux changes the popup
/// that is open. It reads the width only for a new one (tmux 3.8, `cmd_display_popup_exec`), so 0 makes that an
/// error, and this opens none. tmux next-3.9 has a popup in a pane, and its border says that pane's title.
/// A script calls it by [`border`]. Each title is written once: a tmux that hangs would hold every frame, so one that did
/// not land waits for [`border_missed`].
pub fn name_border(g: &Glyphs, area: Rect, name: &str, fact: Fact<'_>) {
    let Some(client) = popup() else { return };
    // the border's line and a space stand at each end
    let t = title(g, usize::from(area.width).saturating_sub(4), name, fact);
    let mut last = SAID.lock().unwrap_or_else(PoisonError::into_inner);
    if last.0 != t {
        let mut took = crate::data::tmux_write(&["display-popup", "-c", &client, "-w", "0", "-T", &t]).is_some();
        // in a popup of 3.8 TMUX_PANE is unset, or another pane's from where the server was started
        if let Ok(pane) = std::env::var("TMUX_PANE")
            && crate::data::tmux(&["display-message", "-p", "-t", &pane, "#{E:@cockpit_own}"]).is_some_and(|own| own.trim() == "1")
        {
            took = crate::data::tmux_write(&["select-pane", "-t", &pane, "-T", &t]).is_some();
        }
        *last = (t, !took);
    }
}

/// `cockpit-tui border <name> [<place>]`: [`name_border`] for a script whose program names no view, as revdiff. Outside such a
/// popup it does nothing.
pub fn border(args: &[String]) -> i32 {
    let (name, fact) = match args {
        [name] => (name, Fact::NONE),
        [name, place] => (name, Fact::Place(place)),
        _ => {
            crate::out::err_line("usage: cockpit-tui border <name> [<place>]");
            return 2;
        }
    };
    match crossterm::terminal::size() {
        Ok((w, h)) => {
            name_border(&Theme::load().g, Rect::new(0, 0, w, h), name, fact);
            0
        }
        Err(e) => {
            crate::out::err_line(format_args!("cockpit-tui: border: {e}"));
            1
        }
    }
}

/// The frame of one screen (#3238): the first row, the text's room and the key line. It draws no border, as tmux
/// or the terminal has one around it. `title` is the view's name and a short fact, which a popup's border says. None
/// is no name and no first row.
pub struct Shell<'a> {
    pub title: Option<(&'a str, Fact<'a>)>,
    /// the keys, in the order Enter, other actions, move, help, esc
    pub hints: Vec<(String, String)>,
    /// what is on the screen of what there is, as "1-13 of 21"; "" when all of it is
    pub count: String,
}

/// The parts of `area`, with a first row when `titled`.
pub fn areas(area: Rect, titled: bool) -> Areas {
    let roomy = roomy(area);
    areas_with(area, titled, (roomy, roomy))
}

/// Whether a screen of `area` has an empty row over its text and one over the key line.
pub fn roomy(area: Rect) -> bool {
    area.height >= ROOMY.1
}

/// [`areas`] of a screen that says itself whether it has room for the empty rows, under the title and over the key line.
pub fn areas_with(area: Rect, titled: bool, (under, over): (bool, bool)) -> Areas {
    let side = if area.width < ROOMY.0 { 1 } else { 2 };
    let inner = Rect {
        x: area.x + side.min(area.width),
        width: area.width.saturating_sub(2 * side),
        ..area
    };
    let [first, _, body, _, keys] = Layout::vertical([
        Constraint::Length(u16::from(titled)),
        Constraint::Length(under.into()),
        Constraint::Min(0),
        Constraint::Length(over.into()),
        Constraint::Length(1),
    ])
    .areas(inner);
    Areas { first, body, keys }
}

/// The parts of `area` for a screen whose [`Shell`] has a name: a popup's border says it, so no first row does.
pub fn room(area: Rect) -> Areas {
    areas(area, popup().is_none())
}

/// The rows of a frame with `body` rows in it and no empty ones.
pub fn rows_for(body: usize, titled: bool) -> usize {
    body + 1 + usize::from(titled)
}

impl Areas {
    pub fn rows(&self) -> usize {
        usize::from(self.body.height)
    }

    pub fn cols(&self) -> usize {
        usize::from(self.body.width)
    }
}

impl Shell<'_> {
    /// The hints that `w` has room for, and the count where they leave enough: a key that acts comes before it.
    fn line(&self, w: usize) -> (Vec<(String, String)>, &str) {
        // `fit` counts a space at each end, which this line has not
        let mut ps = fit(self.hints.clone(), w + 2, GAP);
        // a phone's line has four at most, and the others stand in the help
        while w < usize::from(ROOMY.0) - 2 && ps.len() > 4 {
            drop_one(&mut ps);
        }
        let room = width(&ps, GAP) + GAP + self.count.width() <= w + 2;
        (ps, if room { &self.count } else { "" })
    }

    /// Clears `area`, and draws the first row and the key line.
    pub fn draw(&self, f: &mut Frame, area: Rect, th: &Theme) -> Drawn {
        let titled = self.title.is_some() && popup().is_none();
        self.draw_at(f, area, &areas(area, titled), th)
    }

    /// [`Shell::draw`] with the parts of `area` as `at` has them.
    pub fn draw_at(&self, f: &mut Frame, area: Rect, at: &Areas, th: &Theme) -> Drawn {
        let row = self.title.filter(|_| popup().is_none());
        f.render_widget(Clear, area);
        let dim = Style::new().fg(th.meta);
        if let Some((name, fact)) = self.title {
            name_border(&th.g, area, name, fact);
        }
        if let Some((name, fact)) = row {
            let w = usize::from(at.first.width);
            let name = th.g.trunc(name, w);
            let fact = fact.cut(&th.g, w.saturating_sub(name.width() + FACT_GAP.len()));
            f.render_widget(
                Line::from(vec![Span::styled(name, heading(th)), Span::raw(FACT_GAP), Span::styled(fact, dim)]),
                at.first,
            );
        }
        let (ps, count) = self.line(usize::from(at.keys.width));
        let (mut drawn, mut rest) = (Drawn::default(), at.keys);
        for (k, v) in &ps {
            let used = (drawn.hint(f, rest, th, k, v) + GAP as u16).min(rest.width);
            rest = Rect {
                x: rest.x + used,
                width: rest.width - used,
                ..rest
            };
        }
        f.render_widget(Line::styled(count, dim).right_aligned(), rest);
        drawn
    }
}

/// The mark of the lit row, or a blank. It stands in the column left of the text, and the row's name is bold.
pub fn lit(th: &Theme, on: bool) -> Span<'static> {
    if on {
        Span::styled(th.g.active, name(th, true))
    } else {
        Span::raw(" ")
    }
}

/// The name of a row, an answer or a word to choose: blue and bold when it is the lit one. What stands beside it
/// looks the same on every row.
pub fn name(th: &Theme, lit: bool) -> Style {
    if lit {
        Style::new().fg(th.accent).add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(th.value)
    }
}

/// A heading inside a screen: bold, in the colour of the text.
pub fn heading(th: &Theme) -> Style {
    Style::new().fg(th.value).add_modifier(Modifier::BOLD)
}

/// A line that says what happened: after the error's mark in the colour of what failed, after the warning's in that
/// of a warning, and any other in `rest`.
pub fn said(th: &Theme, text: &str, rest: Color) -> Style {
    let after = |mark: &str| text.strip_prefix(mark).is_some_and(|t| t.starts_with(' '));
    let colour = match (after(th.g.error), after(th.g.warn)) {
        (true, _) => th.needs,
        (_, true) => th.error,
        _ => rest,
    };
    Style::new().fg(colour)
}

/// The card of a screen under its own limit, `least`. Some when it was drawn, and nothing else is to be.
pub fn small(f: &mut Frame, area: Rect, th: &Theme, least: (u16, u16)) -> Option<Drawn> {
    too_small(area, least).then(|| small_card(f, area, th, "close"))
}

/// The card of [`small`]. `esc` is what esc does under it.
pub fn small_card(f: &mut Frame, area: Rect, th: &Theme, esc: &str) -> Drawn {
    f.render_widget(Clear, area);
    let [text, back] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(area);
    let said = wrap("Make the window larger or rotate", usize::from(area.width).max(1));
    let said: Vec<Line> = said.into_iter().map(|l| Line::styled(l, Style::new().fg(th.value))).collect();
    f.render_widget(Paragraph::new(said), text);
    let mut drawn = Drawn::default();
    drawn.hint(f, back, th, "esc", esc);
    drawn
}

pub fn too_small(area: Rect, least: (u16, u16)) -> bool {
    area.width < least.0 || area.height < least.1
}

/// The help's offset after a scroll key, or `None` for any other key, which
/// closes it. `bottom` is the last offset, `room` the rows on screen.
pub fn scroll(code: KeyCode, top: usize, bottom: usize, room: usize) -> Option<usize> {
    let top = top.min(bottom);
    if room == 0 {
        // no rows on screen: an offset that moved would show nothing
        return matches!(
            code,
            KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown | KeyCode::Char('j' | 'k')
        )
        .then_some(top);
    }
    let page = room.saturating_sub(1).max(1);
    let t = match code {
        KeyCode::Up | KeyCode::Char('k') => top.saturating_sub(1),
        KeyCode::Down | KeyCode::Char('j') => top + 1,
        KeyCode::PageUp => top.saturating_sub(page),
        KeyCode::PageDown => top + page,
        _ => return None,
    };
    Some(t.min(bottom))
}

/// The lines of the help `ks` in a window over `area`, each with its key. A row with an empty key is a heading. A text
/// that is too long goes on under itself, as nothing else shows the rest of it.
fn help_lines(ks: &[(String, String)], area: Rect) -> Vec<(usize, &str, String)> {
    let w = usize::from(help_text(area).width);
    let kw = key_width(ks);
    let mut out = vec![];
    for (n, (k, v)) in ks.iter().enumerate() {
        let room = if k.is_empty() { w } else { w.saturating_sub(kw + 2) };
        for (i, l) in wrap(v, room).into_iter().enumerate() {
            match k.is_empty() {
                true => out.push((n, "", l)),
                // a blank is no heading's key, so the line keeps the look of its row
                false => out.push((n, if i == 0 { k.as_str() } else { " " }, l)),
            }
        }
    }
    out
}

fn key_width(ks: &[(String, String)]) -> usize {
    ks.iter().map(|(k, _)| k.width()).max().unwrap_or(0)
}

/// [`scroll`] of the help `ks` over `area`.
pub fn help_scroll(code: KeyCode, top: usize, ks: &[(String, String)], area: Rect) -> Option<usize> {
    let rows = help_room(area);
    scroll(code, top, help_lines(ks, area).len().saturating_sub(rows), rows)
}

/// The `?` help over the whole area, one column: a screen too small for a card
/// would clip the rows it exists to show.
/// Returns the count of its lines and the rows shown, to clamp the scroll by, and what takes a tap.
pub fn help(f: &mut Frame, area: Rect, th: &Theme, ks: &[(String, String)], top: usize) -> (usize, usize, Drawn) {
    help_marks(f, area, th, ks, &[], top)
}

/// [`help`] where some rows explain a mark and no key: `marks` has the style of such a row at its place in `ks`.
pub fn help_marks(
    f: &mut Frame,
    area: Rect,
    th: &Theme,
    ks: &[(String, String)],
    marks: &[Option<Style>],
    top: usize,
) -> (usize, usize, Drawn) {
    let all = help_lines(ks, area);
    let (total, rows) = (all.len(), help_room(area));
    let top = top.min(total.saturating_sub(rows));
    let last = (top + rows).min(total);
    let kv = |k: &str, v: &str| (k.to_string(), v.to_string());
    let (mut hints, mut count) = (vec![kv("esc", "back")], String::new());
    if top > 0 || last < total {
        hints.insert(0, kv(th.g.key_updown, "scroll"));
        count = format!("{}-{last} of {total}", top + 1);
    }
    let shell = Shell {
        title: (!named()).then_some(("Keys", Fact::NONE)),
        hints,
        count,
    };
    let drawn = shell.draw(f, area, th);
    let inner = help_text(area);
    let kw = key_width(ks);
    let lines: Vec<Line> = all
        .into_iter()
        .skip(top)
        .take(rows)
        .map(|(n, k, v)| {
            if k.is_empty() {
                return Line::styled(v, heading(th));
            }
            let style = marks.get(n).copied().flatten().unwrap_or(Style::new().fg(th.accent));
            Line::from(vec![
                Span::styled(format!("{k}{}  ", " ".repeat(kw - k.width())), style),
                Span::styled(v, Style::new().fg(th.value)),
            ])
        })
        .collect();
    f.render_widget(Paragraph::new(lines), inner);
    (total, rows, drawn)
}

/// Where [`help`] draws its rows.
pub fn help_text(area: Rect) -> Rect {
    Rect {
        y: area.y + u16::from(!bordered()),
        height: help_room(area) as u16,
        ..room(area).body
    }
}

/// The rows of [`help`]: all but the name's and the key line, however high the window is.
pub fn help_room(area: Rect) -> usize {
    usize::from(area.height).saturating_sub(1 + usize::from(!bordered()))
}

/// The first `rows` lines of `text`, each cut to `w` columns by
/// [`crate::theme::Glyphs::trunc`] and drawn in `st`, never wrapped: a preview's columns are its
/// meaning, as in code or a drawn layout. The picker's preview and the question window's.
pub fn cut(th: &Theme, text: &str, w: usize, rows: usize, st: Style) -> Vec<Line<'static>> {
    text.lines().take(rows).map(|l| Line::styled(th.g.trunc(l, w), st)).collect()
}

/// The line that ends a body cut short: `… N more lines`, in the `meta` colour, its words
/// saying the cut under `NO_COLOR` too. The panel's body and the question window's preview.
pub fn more(th: &Theme, n: usize) -> Line<'static> {
    let s = if n == 1 { "" } else { "s" };
    styled(format!("{} {n} more line{s}", th.g.ellipsis), Style::new().fg(th.meta))
}

/// One option as [`question`] draws it: the label, the mark before it, and the note wrapped in full
/// under it. The fact stands at the right end of a label of one line, and else has a row under it. The
/// warning is right under these, before the note, so that a long note never hides it. The bar parts (a
/// name, the bar, a number) go on lines of their own at the end, joined by a space; the bar follows the
/// name when `bar_full`, the width of the question's largest bar, fits after it, and starts the next line
/// otherwise, so every option's bar starts at one column.
/// The panel passes no note, warning or bar.
pub struct Row {
    pub label: String,
    pub note: String,
    pub mark: String,
    pub fact: Option<&'static str>,
    pub warning: Option<Span<'static>>,
    pub bar: Vec<Span<'static>>,
    pub bar_full: usize,
}

/// A [`Row`] as drawn. The first `head` of its lines are its label, fact and warning.
pub struct Tile {
    pub lines: Vec<Line<'static>>,
    pub head: usize,
}

/// What comes before a [`tile`]'s text: the cursor, the number and `mark`. A text under the
/// first line starts at its width.
pub fn lead(th: &Theme, sel: bool, n: usize, mark: &str) -> String {
    let cur = if sel { th.g.active } else { " " };
    format!("{cur}{n} {mark}")
}

/// A picker entry: the cursor, the number, the text wrapped under itself, and
/// a description only where it fits whole or ends in an ellipsis.
pub fn tile(th: &Theme, sel: bool, n: usize, mark: &str, text: &str, extra: &str, w: usize) -> Vec<Line<'static>> {
    let st = name(th, sel);
    let lead = lead(th, sel, n, mark);
    let pad = " ".repeat(lead.width());
    // the description is a gloss on the name: under 50 columns it would be cut to nothing useful
    let show = !extra.is_empty() && w >= 50;
    let text = if show { format!("{text:<16}") } else { text.to_string() };
    let mut out: Vec<Line<'static>> = wrap(&text, w.saturating_sub(lead.width()))
        .into_iter()
        .enumerate()
        .map(|(i, l)| styled(format!("{}{l}", if i == 0 { &lead } else { &pad }), st))
        .collect();
    let room = w.saturating_sub(out[0].width() + 2);
    if show && room >= 10 {
        out[0]
            .spans
            .push(Span::styled(format!("  {}", th.g.trunc(extra, room)), Style::new().fg(th.meta)));
    }
    out
}

/// A row's bar line (see [`Row`]): its parts, a space between them, each starting a new line
/// when it does not fit in the room. The second part, the bar, counts as `full` wide, so it
/// moves under the name on every option alike. A part wider than the room wraps alone.
fn bar_lines(bar: &[Span<'static>], full: usize, tw: usize, pad: &str, dim: Style) -> Vec<Line<'static>> {
    let room = tw.saturating_sub(pad.width());
    let (mut out, mut line, mut used): (Vec<Line<'static>>, Vec<Span<'static>>, usize) = (vec![], vec![], 0);
    for (i, part) in bar.iter().enumerate() {
        let pw = part.width();
        let need = if i == 1 { full.max(pw) } else { pw };
        if !line.is_empty() && used + 1 + need > room {
            out.push(Line::from(std::mem::take(&mut line)));
            used = 0;
        }
        if pw > room {
            out.extend(many(&part.content, tw, pad, part.style));
            continue;
        }
        if line.is_empty() {
            line.push(Span::raw(pad.to_string()));
        } else {
            line.push(Span::styled(" ", dim));
            used += 1;
        }
        used += pw;
        line.push(part.clone());
    }
    if !line.is_empty() {
        out.push(Line::from(line));
    }
    out
}

/// Where text goes in `body`, from the window's edge, as the mark of a lit row stands in the margin.
pub fn with_margin(area: Rect, body: Rect) -> Rect {
    Rect {
        x: area.x,
        width: body.right().saturating_sub(area.x),
        ..body
    }
}

/// A row of [`choice`]: its text, the letter before it and the fact after it.
#[derive(Clone, Copy, Default)]
pub struct Answer<'a> {
    pub key: Option<char>,
    pub text: &'a str,
    pub note: &'a str,
}

/// The row of [`choice`] that changes nothing. It is the first one, and lit at the start.
pub const NO: Answer = Answer {
    key: None,
    text: crate::buttons::NO,
    note: "",
};

/// `text` in lines of whole sentences, as many in one as `w` has room for.
fn sentences(text: &str, w: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in text.split_inclusive(". ").map(str::trim_end) {
        match out.last_mut().filter(|l| l.width() + 1 + s.width() <= w) {
            Some(l) => *l += &format!(" {s}"),
            None => out.push(s.into()),
        }
    }
    out
}

/// The question's lines in `body`, no wider than text that reads well, each with its part: 0 the question, 1 what a
/// yes to it loses, 2 what `say` has after its first new line.
fn asked(g: &Glyphs, say: &str, lost: &str, body: Rect) -> Vec<(usize, String)> {
    let (first, rest) = say.split_once('\n').unwrap_or((say, ""));
    let mut out = Vec::new();
    for (part, text) in [first, lost, rest].into_iter().enumerate() {
        let text = g.words(text);
        for l in text.split('\n').filter(|l| !l.is_empty()) {
            let w = usize::from(body.width.min(86));
            // what one agent does stands after its mark, and is cut to one row
            if part == 0 && marks(g).iter().any(|m| l.split(' ').next() == Some(m)) {
                out.push((part, g.trunc(l, w)));
            } else if part == 1 {
                out.extend(sentences(l, w).iter().flat_map(|l| wrap(l, w)).map(|l| (part, l)));
            } else {
                out.extend(wrap(l, w).into_iter().map(|l| (part, l)));
            }
        }
    }
    out
}

/// The marks of an agent's state.
fn marks(g: &Glyphs) -> [&'static str; 6] {
    [g.needs, g.error, g.running, g.since[0], g.done, g.idle]
}

/// `l` in `style`, a state's mark in it in the state's own colour.
fn marked(th: &Theme, l: &str, style: Style) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    for (i, word) in l.split(' ').enumerate() {
        if i > 0 {
            out.push(Span::styled(" ", style));
        }
        let state = marks(&th.g).iter().position(|m| *m == word);
        let c = state.map(|i| {
            th.glyph(
                [
                    State::NeedsInput,
                    State::Error,
                    State::Running,
                    State::Behind,
                    State::Done,
                    State::Unknown,
                ][i],
            )
            .1
        });
        out.push(Span::styled(word.to_string(), c.map_or(style, |c| style.fg(c))));
    }
    out
}

/// #2671: whether the whole question and its `n` rows show in `body`. Where they do not, [`choice`] says so in
/// place of a cut question, and nothing may say yes.
pub fn choice_fits(g: &Glyphs, say: &str, lost: &str, n: usize, body: Rect) -> bool {
    asked(g, say, lost, body).len() + n <= usize::from(body.height)
}

/// A question with a row for each answer, which show while `lit` says which is lit. What `say` has after its
/// first new line is dim.
#[derive(Clone, Copy)]
pub struct Choice<'a> {
    pub say: &'a str,
    /// what a yes loses, in the warning color under the question; empty for nothing
    pub lost: &'a str,
    pub rows: &'a [Answer<'a>],
    pub lit: Option<usize>,
}

/// Draws `c` in `body`. Each row is [`Hit::Answer`] of its place.
pub fn choice(f: &mut Frame, area: Rect, body: Rect, th: &Theme, c: &Choice, drawn: &mut Drawn) {
    let (g, Choice { say, lost, rows, lit }) = (&th.g, *c);
    let (text, dim) = (Style::new().fg(th.value), Style::new().fg(th.meta));
    let at = with_margin(area, body);
    let fits = choice_fits(g, say, lost, rows.len(), body);
    let mut say = if fits {
        asked(g, say, lost, body)
    } else {
        let taller = "Make the window taller to read the whole question. It takes no yes until then.";
        wrap(taller, usize::from(body.width)).into_iter().map(|l| (0, l)).collect()
    };
    if say.len() + 1 + rows.len() <= usize::from(body.height) {
        say.push((0, String::new()));
    }
    let margin = usize::from(body.x - area.x);
    let mut lines: Vec<Line> = say
        .into_iter()
        .map(|(part, l)| {
            let mut row = vec![Span::raw(" ".repeat(margin))];
            row.extend(marked(th, &l, [text, Style::new().fg(th.error), dim][part]));
            Line::from(row)
        })
        .collect();
    let wide = rows.iter().map(|r| r.text.width()).max().unwrap_or(0);
    for (i, r) in rows.iter().enumerate().filter(|_| fits && lit.is_some()) {
        let lit = lit == Some(i);
        let key = r.key.map(|k| format!("{k}  ")).unwrap_or_default();
        let room = usize::from(body.width).saturating_sub(key.width());
        let says = g.trunc(&g.words(r.text), room);
        let mut row = vec![
            self::lit(th, lit),
            Span::styled(format!("{}{key}{says}", " ".repeat(margin.saturating_sub(1))), name(th, lit)),
        ];
        if !r.note.is_empty() {
            let gap = wide.saturating_sub(says.width()) + 3;
            let note = g.trunc(r.note, room.saturating_sub(says.width() + gap));
            row.push(Span::styled(format!("{}{note}", " ".repeat(gap)), dim));
        }
        if let Some(row) = at.rows().nth(lines.len()) {
            drawn.add(row, Hit::Answer(i));
        }
        lines.push(Line::from(row));
    }
    f.render_widget(Paragraph::new(lines), at);
}

/// A question as the panel and the question window draw it: the text at `w`, a blank line, then each
/// option's tile at `tw`.
/// An option's note is wrapped whole under its label, at the label's column,
/// at every width: a cut description cannot tell two options apart (#1506).
/// Returns the head's lines and each option's, so the caller lays them out.
pub fn question(th: &Theme, text: &str, rows: &[Row], sel: usize, w: usize, tw: usize) -> (Vec<Line<'static>>, Vec<Tile>) {
    let mut head = many(text, w, "", heading(th));
    head.push(plain(""));
    let dim = Style::new().fg(th.meta);
    let options = rows
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let mark = if r.mark.is_empty() { String::new() } else { format!("{} ", r.mark) };
            let mut out = tile(th, i == sel, i + 1, &mark, &r.label, "", tw);
            let pad = " ".repeat(lead(th, i == sel, i + 1, &mark).width());
            if let Some(fact) = r.fact {
                let gap = tw.saturating_sub(out[0].width() + fact.width());
                if out.len() == 1 && gap >= 2 {
                    out[0].spans.push(Span::styled(format!("{}{fact}", " ".repeat(gap)), dim));
                } else {
                    out.extend(many(fact, tw, &pad, dim));
                }
            }
            if let Some(says) = &r.warning {
                out.extend(many(&says.content, tw, &pad, says.style));
            }
            let head = out.len();
            if !r.note.is_empty() {
                out.extend(many(&r.note, tw, &pad, dim));
            }
            out.extend(bar_lines(&r.bar, r.bar_full, tw, &pad, dim));
            Tile { lines: out, head }
        })
        .collect();
    (head, options)
}
