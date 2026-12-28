//! `cockpit-tui accounts pick`: the accounts picker, in the popup scripts/tm opens on prefix y. A
//! row per account: its name, its login's email, then what is left of its 5-hour and its weekly
//! window, each as a bar, the share left and the time to the window's reset, from the account's
//! kept reading (data/accounts.rs). As the picker opens, each folder's claude says whether it is
//! logged in (#1846): a row's name is faint until it answers, and a folder that is not logged in,
//! or whose claude gives no answer, says `not logged in` or `login unknown` in place of its
//! windows. Enter still starts claude on it. The screen is pick.rs's with no filter, since its
//! keys are commands. Like the saves picker it writes one action line and the caller
//! (`scripts/tm`) acts on it: `start <name>` or `add`.
use crate::backend::WideCellBackend;
use crate::board::AGED;
use crate::data::accounts::{Said, said};
use crate::data::{Lines, Window, fmt_dur};
use crate::pick::{self, Look, Pick};
use crate::sessions::{Act, emit};
use crate::theme::{Glyphs, Theme};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEvent};
use ratatui::Frame;
use ratatui::Terminal;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use std::sync::mpsc::TryRecvError;
use unicode_width::UnicodeWidthStr;

/// One account as the picker gets it: its name, the email of its login, none, or why its global
/// config cannot be read ([`login`](crate::data::accounts::login), #1817), its kept reading as
/// [`reading`](crate::data::accounts::reading) reads it, and whether its folder is logged in as
/// its claude's `auth status` said ([`auth_said`](crate::data::accounts::auth_said), #1846):
/// `None` until it answers, then logged in or not, or why there is no answer.
pub struct Account {
    pub name: String,
    pub email: Result<Option<String>, String>,
    pub reading: Result<Option<String>, String>,
    /// How long its plan limit still closes it ([`left`](crate::data::accounts::limit::left), #3089).
    pub limit: Option<u64>,
    pub login: Option<Result<bool, String>>,
}

/// How often the picker looks for a login's answer while one is due (#1846).
const ANSWER_TICK: std::time::Duration = std::time::Duration::from_millis(100);

/// #1846: each account's login as its claude said it, by the account's index in the picker.
pub type Answers = std::sync::mpsc::Receiver<(usize, Result<bool, String>)>;

/// What a key or a click asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Continue,
    /// Start claude as the account named, in a new window.
    Start(String),
    /// Add an account.
    Add,
    Cancel,
}

/// The widest a name is drawn: a longer one is cut with an ellipsis.
pub const NAME_MAX: usize = 12;

/// The narrowest the email column is drawn, cut in the middle: narrower, the email moves to the
/// header.
pub const EMAIL_MIN: usize = 20;

/// #1817: what the email's place says for an account whose global config cannot be read, never
/// the dash of no email.
pub const EMAIL_UNKNOWN: &str = "email unknown";

/// The selection mark and the blank after it, before the name.
const LEAD: usize = 2;

/// The blank between two columns.
const GAP: &str = "  ";

/// After the weekly window, when the row has room: it runs ahead of its pace (#1602).
const AHEAD: &str = " ahead";

/// What a row has room for: the email's cells, none when the email is in the header, the cells of
/// each bar, none for no bar, and whether each window shows the time to its reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fit {
    pub email: usize,
    pub bar: usize,
    pub resets: bool,
}

impl Fit {
    /// One window's cells: `5h `, the bar and a blank, the share in 4, then a blank and the reset
    /// in 5.
    fn window(self) -> usize {
        let bar = if self.bar > 0 { self.bar + 1 } else { 0 };
        3 + bar + 4 + if self.resets { 6 } else { 0 }
    }

    /// The cells before the windows: the mark, the name `name_w` wide, and the email's column.
    fn lead(self, name_w: usize) -> usize {
        LEAD + name_w + GAP.len() + if self.email > 0 { self.email + GAP.len() } else { 0 }
    }

    /// The cells a row with names `name_w` wide has.
    fn cells(self, name_w: usize) -> usize {
        self.lead(name_w) + 2 * self.window() + GAP.len()
    }

    /// The cells such a row needs: one more while the windows show their reset, as the header's
    /// last `resets` runs a cell past its window.
    fn need(self, name_w: usize) -> usize {
        self.cells(name_w) + usize::from(self.resets)
    }
}

/// The widest layout whose row fits `w` cells, with names `name_w` wide and the longest email
/// `email_w`: the email's column, cut in the middle to fit but [`EMAIL_MIN`] wide at least, with
/// bars of 10 cells, then of 5. Then, the email in the header, bars of 10, of 5, none, and no
/// reset, the floor, whatever `w` is.
pub fn fit(w: usize, name_w: usize, email_w: usize) -> Fit {
    const BARS: [(usize, bool); 4] = [(10, true), (5, true), (0, true), (0, false)];
    let column = BARS[..2].iter().filter(|_| email_w > 0).find_map(|&(bar, resets)| {
        let f = Fit { email: 0, bar, resets };
        let email = email_w.min(w.saturating_sub(f.need(name_w) + GAP.len()));
        (email >= email_w.min(EMAIL_MIN)).then_some(Fit { email, ..f })
    });
    column.unwrap_or_else(|| {
        BARS.into_iter()
            .map(|(bar, resets)| Fit { email: 0, bar, resets })
            .find(|f| f.need(name_w) <= w)
            .unwrap_or(Fit {
                email: 0,
                bar: 0,
                resets: false,
            })
    })
}

/// `left`, the share left in percent, as `w` cells: how many are whole, and whether a half cell
/// follows them, for half a cell or more, as claude-swap draws its bar (tui/widgets.py).
pub fn bar_cells(left: u8, w: usize) -> (usize, bool) {
    let halves = usize::from(left.min(100)) * w * 2 / 100;
    (halves / 2, halves % 2 == 1)
}

/// A window's colour: needs while it is the full window that keeps its account closed, error at
/// or under its warning line, done above it.
pub fn colour(w: Window, closed: bool, th: &Theme) -> Color {
    if closed && w.used == 100 {
        th.needs
    } else if w.warn {
        th.error
    } else {
        th.done
    }
}

pub struct View {
    pub pick: Pick,
    accounts: Vec<Account>,
    now: u64,
    lines: Lines,
    g: Glyphs,
}

impl View {
    /// `accounts` in their order, each reading read at `now` and held against `lines`.
    pub fn new(accounts: Vec<Account>, now: u64, lines: Lines, g: Glyphs) -> Self {
        // the email is the file's text: no character that breaks a line or reorders it
        let accounts: Vec<Account> = accounts
            .into_iter()
            .map(|a| Account {
                email: a.email.map(|e| e.map(|e| pick::clean(&e)).filter(|e| !e.is_empty())),
                ..a
            })
            .collect();
        let rows = accounts
            .iter()
            .map(|a| pick::Row {
                key: a.name.clone().into_bytes(),
                text: a.name.clone(),
            })
            .collect();
        let opts = pick::Opts {
            prompt: "start claude as".into(),
            header: String::new(),
            preview: None,
            copy: false,
        };
        let mut pick = Pick::new(rows, &opts, None);
        pick.filter = false;
        pick.help_len = help(&g).len();
        let mut v = Self {
            pick,
            accounts,
            now,
            lines,
            g,
        };
        // the header's row decides where the list starts
        v.pick.header = v.header(0);
        v
    }

    fn name_w(&self) -> usize {
        self.accounts.iter().map(|a| a.name.width()).max().unwrap_or(0).min(NAME_MAX)
    }

    fn email_w(&self) -> usize {
        self.accounts
            .iter()
            .map(|a| match &a.email {
                Ok(Some(e)) => e.width(),
                Ok(None) => 0,
                Err(_) => EMAIL_UNKNOWN.width(),
            })
            .max()
            .unwrap_or(0)
    }

    /// #1846: account `i`'s login, as its claude said it. An index past the accounts changes
    /// nothing. #2017: no answer is logged, by the account's name and with its reason, which the
    /// row has no room for.
    pub fn logged(&mut self, i: usize, said: Result<bool, String>) {
        if let Some(a) = self.accounts.get_mut(i) {
            if let Err(why) = &said {
                crate::data::log(&format!("accounts pick: {}: login unknown: {why}", a.name));
            }
            a.login = Some(said);
        }
    }

    /// #1846: whether a login has yet to answer.
    pub fn checking(&self) -> bool {
        self.accounts.iter().any(|a| a.login.is_none())
    }

    /// #1846: each login's answer that `answers` holds by now, into its row. #2018: the channel
    /// closes once every check has ended, and no answer can come after that, so each row still due
    /// then says its login is unknown.
    pub fn take_answers(&mut self, answers: &Answers) {
        loop {
            match answers.try_recv() {
                Ok((i, said)) => self.logged(i, said),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => break,
            }
        }
        let due: Vec<usize> = self
            .accounts
            .iter()
            .enumerate()
            .filter(|(_, a)| a.login.is_none())
            .map(|(i, _)| i)
            .collect();
        for i in due {
            self.logged(i, Err("the check ended with no answer".into()));
        }
    }

    pub fn selected(&self) -> Option<&Account> {
        let &i = self.pick.shown.get(self.pick.sel)?;
        self.accounts.get(i)
    }

    fn start(a: &Account) -> Step {
        Step::Start(a.name.clone())
    }

    /// pick.rs takes ^C, Esc and the moves, and the letters are this screen's.
    pub fn key(&mut self, k: KeyEvent, area: Rect) -> Step {
        if pick::too_small(area) || self.pick.help.is_some() {
            return match self.pick.key(k, area) {
                pick::Outcome::Cancel => Step::Cancel,
                _ => Step::Continue,
            };
        }
        let plain = k.modifiers.difference(KeyModifiers::SHIFT).is_empty();
        let k = match k.code {
            KeyCode::Enter => return self.selected().map_or(Step::Continue, Self::start),
            KeyCode::Char(c @ '1'..='9') if plain => {
                let i = usize::from(c as u8 - b'1');
                return self.accounts.get(i).map_or(Step::Continue, Self::start);
            }
            KeyCode::Char('a') if plain => return Step::Add,
            KeyCode::Char('q') if plain => return Step::Cancel,
            KeyCode::Char('j') if plain => KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
            KeyCode::Char('k') if plain => KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
            _ => k,
        };
        match self.pick.key(k, area) {
            pick::Outcome::Cancel => Step::Cancel,
            _ => Step::Continue,
        }
    }

    /// A click selects; a click on the row already selected starts it, so a stray tap never does.
    pub fn mouse(&mut self, m: MouseEvent, area: Rect) -> Step {
        if pick::too_small(area) || self.pick.help.is_some() {
            return Step::Continue;
        }
        self.pick.header = self.header(row_width(area, &self.pick));
        let hit = self.pick.click_chooses(m, area);
        match self.selected() {
            Some(a) if hit => Self::start(a),
            _ => Step::Continue,
        }
    }

    /// The line under the prompt: each column's name over the columns a row of `w` cells has. When
    /// the email has no column, the selected account's name and email. pick.rs draws it one cell
    /// in, where a row has the blank after its mark.
    pub fn header(&self, w: usize) -> String {
        let (nw, ew) = (self.name_w(), self.email_w());
        let f = fit(w, nw, ew);
        if f.email == 0
            && ew > 0
            && let Some(a) = self.selected()
        {
            let name = self.g.trunc(&a.name, NAME_MAX);
            let room = w.saturating_sub(name.width() + 3);
            let email = match &a.email {
                Ok(Some(e)) => self.g.trunc_middle(e, room),
                Ok(None) => "no email".into(),
                Err(_) => EMAIL_UNKNOWN.into(),
            };
            return format!("{name} {} {email}", self.g.dot);
        }
        let email = if f.email > 0 {
            format!("{:<w$}{gap}", "email", w = f.email, gap = GAP)
        } else {
            String::new()
        };
        let title = |t: &str| {
            if f.resets {
                format!("{t:<w$}resets", w = f.window() - 5)
            } else {
                format!("{t:<w$}", w = f.window())
            }
        };
        let lead = " ".repeat(LEAD - 1 + nw);
        format!("{lead}{gap}{email}{}{gap}{}", title("5h left"), title("7d left"), gap = GAP)
            .trim_end()
            .to_string()
    }

    /// Account `i`'s row in `w` cells, selected or not.
    pub fn line(&self, i: usize, sel: bool, w: usize, th: &Theme) -> Line<'static> {
        let Some(a) = self.accounts.get(i) else {
            return Line::default();
        };
        let nw = self.name_w();
        let f = fit(w, nw, self.email_w());
        let value = Style::new().fg(th.value);
        // #1846: faint until its claude says whether the folder is logged in
        let name = if a.login.is_some() { value } else { Style::new().fg(th.faint) };
        let mut spans = vec![
            if sel {
                Span::styled(self.g.active, Style::new().fg(th.accent))
            } else {
                Span::raw(" ")
            },
            Span::raw(" "),
            Span::styled(
                padded(self.g.trunc(&a.name, nw), nw),
                if sel { name.add_modifier(Modifier::BOLD) } else { name },
            ),
            Span::raw(GAP),
        ];
        if f.email > 0 {
            let (email, c) = match &a.email {
                Ok(Some(e)) => (self.g.trunc_middle(e, f.email), th.value),
                Ok(None) => (self.g.dash.to_string(), th.meta),
                Err(_) => (self.g.trunc(EMAIL_UNKNOWN, f.email), th.meta),
            };
            spans.push(Span::styled(padded(email, f.email), Style::new().fg(c)));
            spans.push(Span::raw(GAP));
        }
        let login = match &a.login {
            Some(Ok(false)) => Some(("not logged in", th.needs)),
            Some(Err(_)) => Some(("login unknown", th.meta)),
            Some(Ok(true)) | None => None,
        };
        if let Some((words, c)) = login {
            let room = w.saturating_sub(f.lead(nw));
            spans.push(Span::styled(self.g.trunc(words, room), Style::new().fg(c)));
            return Line::from(spans);
        }
        match said(a.reading.clone(), a.limit, self.now, self.lines) {
            Said::Open(Some(open), closed) => {
                let (closed, dim) = (closed.is_some(), open.age >= AGED);
                spans.extend(self.window("5h", open.five, closed, dim, f, th));
                spans.push(Span::raw(GAP));
                spans.extend(self.window("7d", open.week, closed, dim, f, th));
                if open.ahead && w >= f.cells(nw) + AHEAD.len() {
                    spans.push(Span::styled(AHEAD, Style::new().fg(th.meta)));
                }
            }
            s => {
                let c = if matches!(s, Said::Open(None, Some(_))) {
                    th.needs
                } else {
                    th.meta
                };
                let words = pick::clean(&s.words().unwrap_or_default());
                let room = w.saturating_sub(f.lead(nw));
                spans.push(Span::styled(self.g.trunc(&words, room), Style::new().fg(c)));
            }
        }
        Line::from(spans)
    }

    /// One window's cells: its label, the bar of what is left, the share left and the time to its
    /// reset. A window the reading lacks is a track and a dash. `closed`: the account is closed,
    /// so its full window takes the needs colour. `dim`: the reading is [`AGED`] old.
    fn window(&self, label: &str, w: Option<Window>, closed: bool, dim: bool, f: Fit, th: &Theme) -> Vec<Span<'static>> {
        let faded = |s: Style| if dim { s.add_modifier(Modifier::DIM) } else { s };
        let (meta, faint) = (Style::new().fg(th.meta), Style::new().fg(th.faint));
        let mut out = vec![Span::styled(format!("{label} "), meta)];
        let Some(w) = w else {
            if f.bar > 0 {
                out.push(Span::styled(self.g.bar_track.repeat(f.bar), faint));
                out.push(Span::raw(" "));
            }
            out.push(Span::styled(format!("{:>4}", self.g.dash), meta));
            if f.resets {
                out.push(Span::raw(" ".repeat(6)));
            }
            return out;
        };
        let left = 100 - w.used;
        let c = faded(Style::new().fg(colour(w, closed, th)));
        if f.bar > 0 {
            let (full, half) = bar_cells(left, f.bar);
            let fill = self.g.bar_fill.repeat(full) + if half { self.g.bar_half } else { "" };
            out.push(Span::styled(fill, c));
            out.push(Span::styled(
                self.g.bar_track.repeat(f.bar - full - usize::from(half)),
                faded(faint),
            ));
            out.push(Span::raw(" "));
        }
        out.push(Span::styled(format!("{:>4}", format!("{left}%")), c));
        if f.resets {
            out.push(Span::styled(format!(" {:<5}", fmt_dur(w.left)), faded(meta)));
        }
        out
    }
}

fn padded(s: String, w: usize) -> String {
    let n = w.saturating_sub(s.width());
    s + &" ".repeat(n)
}

/// The cells a row has: pick.rs draws each in its list's width less two.
fn row_width(area: Rect, p: &Pick) -> usize {
    usize::from(pick::geo(area, p).list.width).saturating_sub(2)
}

fn hints(g: &Glyphs) -> Vec<(String, String)> {
    let h = |k: &str, v: &str| (k.to_string(), v.to_string());
    vec![
        h(g.key_enter, "start"),
        h("1-9", "start"),
        h("a", "add"),
        h("F1", "keys"),
        h("esc", "cancel"),
    ]
}

/// The `F1` help.
pub fn help(g: &Glyphs) -> Vec<(String, String)> {
    let r = |k: &str, v: &str| (k.to_string(), v.to_string());
    vec![
        r("", "move"),
        r(&format!("{}  j k  ^N ^P", g.key_updown), "one row"),
        r("PgUp PgDn", "one page"),
        r("Home End", "the first / the last account"),
        r("click  wheel", "select a row, click it again to start it / scroll"),
        r("", "act"),
        r(g.key_enter, "start claude as the account, in a new window"),
        r("1-9", "start claude as the account on that row"),
        r("a", "add an account: log claude in under a new folder"),
        r("", "leave"),
        r("esc  q  ^C", "cancel"),
        r("F1", "this help"),
    ]
}

/// Sets the header for the width drawn, then draws.
pub fn draw(f: &mut Frame, area: Rect, v: &mut View, th: &Theme) {
    v.pick.header = v.header(row_width(area, &v.pick));
    let v: &View = v;
    let row = |r: &pick::Row, sel: bool, w: usize| match v.accounts.iter().position(|a| a.name.as_bytes() == r.key) {
        Some(i) => v.line(i, sel, w, th),
        None => Line::default(),
    };
    let look = Look {
        preview: None,
        title: Some("accounts"),
        hints: Some(hints(&v.g)),
        help: Some(help(&v.g)),
        row: Some(&row),
        empty: None,
    };
    pick::render_with(f, area, &v.pick, th, &look);
}

/// The picker on `accounts`, then its action, written as the saves picker writes its own: to
/// `COCKPIT_ACTION`'s file, else stdout. Exit 0 with an action written, 1 for a cancel (nothing
/// written), 2 with no terminal, 3 when the action could not be written. `open` opens the screen
/// ([`pick::open_screen`]) before anything else. `ask` starts each account's login check once
/// it is open, so a picker that cannot draw asks no claude, and brings each answer by the
/// account's index (#1846): the picker draws as each comes.
pub fn run(
    accounts: Vec<Account>,
    open: impl FnOnce() -> Result<Terminal<WideCellBackend<std::fs::File>>, i32>,
    ask: impl FnOnce() -> Answers,
) -> i32 {
    let mut term = match open() {
        Ok(t) => t,
        Err(c) => return c,
    };
    let file = std::env::var("COCKPIT_ACTION").ok().filter(|f| !f.is_empty());
    let th = Theme::load();
    let mut v = View::new(accounts, crate::data::sessions::now(), crate::data::warn_lines(), th.g);
    let answers = ask();
    let step = loop {
        v.take_answers(&answers);
        let area = pick::screen(&term);
        v.pick.clamp(area);
        if term.draw(|f| draw(f, f.area(), &mut v, &th)).is_err() {
            break Step::Cancel;
        }
        // while a login is due, wake to draw its answer; else wait for a key as before
        let ready = if v.checking() { event::poll(ANSWER_TICK) } else { Ok(true) };
        let s = match ready.and_then(|r| if r { event::read().map(Some) } else { Ok(None) }) {
            Ok(Some(Event::Key(k))) if k.kind != KeyEventKind::Release => v.key(k, area),
            Ok(Some(Event::Mouse(m))) => v.mouse(m, area),
            Ok(_) => Step::Continue,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => Step::Continue,
            Err(_) => Step::Cancel,
        };
        if s != Step::Continue {
            break s;
        }
    };
    drop(term);
    crate::backend::restore(crate::backend::Screen::Tty, false);
    let line = match step {
        Step::Start(name) => format!("start {name}"),
        Step::Add => "add".to_string(),
        Step::Continue | Step::Cancel => return 1,
    };
    match emit(
        &Act {
            line,
            text: None,
            expect: None,
        },
        file.as_deref(),
    ) {
        Ok(()) => 0,
        Err(e) => {
            crate::out::err_line(format_args!("cockpit-tui: accounts: cannot write the action: {e}"));
            3
        }
    }
}
