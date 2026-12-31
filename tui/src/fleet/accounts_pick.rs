//! `cockpit-tui accounts pick`: the accounts picker, in the popup scripts/tm opens on prefix y. A
//! row per account: its number, its name, its login's email, then what is used of its 5-hour and its
//! weekly window, each as a bar and a number, from the account's kept reading (data/accounts.rs). A
//! window that is low has a mark, and the row says when it resets or runs out. As the picker opens, each folder's claude says whether it is
//! logged in (#1846): a row's name is faint until it answers, and a folder that is not logged in,
//! or whose claude gives no answer, says `not logged in` or `login unknown` in place of its
//! windows. Enter still starts claude on it. The screen is pick.rs's with no filter, since its
//! keys are commands. Like the saves picker it writes one action line and the caller
//! (`scripts/tm`) acts on it: `start <name>` or `add`.
use crate::backend::WideCellBackend;
use crate::board::AGED;
use crate::chrome::{self, Input, Taps};
use crate::data::accounts::{Said, said};
use crate::data::{Allowance, Lines, Window, fmt_dur};
use crate::pick::{self, Look, Pick};
use crate::sessions::{Act, emit};
use crate::theme::{Glyphs, Theme};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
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

/// The least cells a name is cut to for the time of a low window.
const NAME_LEAST: usize = 4;

/// The narrowest the email column is drawn, cut at its end: narrower, the email moves to the
/// title.
pub const EMAIL_MIN: usize = 20;

/// #1817: what the email's place says for an account whose global config cannot be read, never
/// the dash of no email.
pub const EMAIL_UNKNOWN: &str = "email unknown";

/// What the title says after its name, where it does not say an email.
const WHAT: &str = "start Claude as";

/// The number of a row, by which its digit starts it, and a blank.
const NUMBER_W: usize = 2;

/// What a row calls its two windows.
const LABELS: [&str; 2] = ["5h", "7d"];

/// The blank between the name and the email.
const GAP: &str = "  ";

/// The cells before a window, in which the mark of a low one stands.
const MARK_W: usize = 3;

/// The room behind the two shares for the time to each reset, 5 cells at most, under "resets". The first has two
/// more, so that its time is not read with the week's window after it.
const TIMES: [usize; 2] = [9, 7];

/// What a row has room for: the email's cells, none when the email is in the title, and the cells of each bar,
/// none for no bar. `times` is the room behind each window's share for the time to its reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fit {
    pub email: usize,
    pub bar: usize,
    pub times: [usize; 2],
}

impl Fit {
    /// The cells of window `i`: `5h `, the bar and a blank, the share in 4, and the room for a time.
    fn window(self, i: usize) -> usize {
        3 + if self.bar > 0 { self.bar + 1 } else { 0 } + 4 + self.times[i]
    }

    /// The cells before the windows: the number and the name, `name_w` wide, and the email's column.
    fn lead(self, name_w: usize) -> usize {
        NUMBER_W + name_w + if self.email > 0 { GAP.len() + self.email } else { 0 }
    }

    /// The cells a row with names `name_w` wide has.
    fn cells(self, name_w: usize) -> usize {
        self.lead(name_w) + 2 * MARK_W + self.window(0) + self.window(1)
    }
}

/// The widest layout whose row fits `w` cells, with names `name_w` wide and the longest email
/// `email_w`: the email's column, cut at its end to fit but [`EMAIL_MIN`] wide at least, beside
/// bars of 10 cells and the times. Then, the email in the title, the times beside bars of 10 or of 5, the bars
/// alone, and none, the floor, whatever `w` is. It never asks which window is low, so no column moves when one
/// turns low.
pub fn fit(w: usize, name_w: usize, email_w: usize) -> Fit {
    let of = |bar, times| Fit { email: 0, bar, times };
    let (wide, none) = (of(10, TIMES), [0; 2]);
    let email = email_w.min(w.saturating_sub(wide.cells(name_w) + GAP.len()));
    if email > 0 && email >= email_w.min(EMAIL_MIN) {
        return Fit { email, ..wide };
    }
    let all = [wide, of(5, TIMES), of(10, none), of(5, none)];
    all.into_iter().find(|f| f.cells(name_w) <= w).unwrap_or(of(0, none))
}

/// When each window of `open` that runs ahead of its pace is used up, with the share used of the first one:
/// "5h runs out in 45m, 7d in 1d".
fn runs_out(open: &Allowance) -> Option<(String, u8)> {
    let out = LABELS.into_iter().zip([open.five, open.week]);
    let mut out = out.filter_map(|(label, w)| Some((label, w?.runs_out()?, w?.used)));
    let (label, left, used) = out.next()?;
    let more = out.map(|(label, left, _)| format!(", {label} in {}", fmt_dur(left)));
    Some((format!("{label} runs out in {}{}", fmt_dur(left), more.collect::<String>()), used))
}

/// The time to the reset of `w` alone, 5 cells at most.
fn resets(w: Window) -> String {
    fmt_dur(w.left)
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
            title: "Accounts".into(),
            fact: String::new(),
            header: String::new(),
            preview: None,
            copy: false,
        };
        let mut pick = Pick::new(rows, &opts, None);
        pick.filter = false;
        pick.kind = |s| chrome::Fact::Name(s);
        // the rows have numbers
        pick.count = Some(String::new());
        pick.keys = help(&g);
        let mut v = Self {
            pick,
            accounts,
            now,
            lines,
            g,
        };
        // the header's row decides where the list starts, and this one where it ends, whichever account is chosen
        v.pick.header = v.header(0);
        v.pick.below = u16::from(v.accounts.iter().any(|a| v.runs_out(a).is_some()));
        v
    }

    fn name_w(&self) -> usize {
        self.accounts.iter().map(|a| a.name.width()).max().unwrap_or(0).min(NAME_MAX)
    }

    /// The names' cells and what else a row of `w` cells has room for. Without bars a low window has its time behind
    /// its share, and names that leave no room are cut.
    fn layout(&self, w: usize) -> (usize, Fit) {
        let nw = self.name_w();
        let mut f = fit(w, nw, self.email_w());
        if f.bar > 0 {
            return (nw, f);
        }
        for a in &self.accounts {
            if let Said::Open(Some(open), _) = said(a.reading.clone(), a.limit, self.now, self.lines) {
                for (room, w) in f.times.iter_mut().zip([open.five, open.week]) {
                    let time = w.filter(Window::low).map_or(0, |w| 1 + resets(w).width());
                    *room = time.max(*room);
                }
            }
        }
        (nw.min(w.saturating_sub(f.cells(0)).max(NAME_LEAST)), f)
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

    /// When the windows of `a` that run ahead of their pace are used up, a share used, and whether the reading is
    /// [`AGED`] old.
    fn runs_out(&self, a: &Account) -> Option<(String, u8, bool)> {
        match said(a.reading.clone(), a.limit, self.now, self.lines) {
            Said::Open(Some(open), _) if a.login != Some(Ok(false)) => runs_out(&open).map(|(text, used)| (text, used, open.age >= AGED)),
            _ => None,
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
            KeyCode::Char('?') if plain => KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE),
            KeyCode::Char('j') if plain => KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
            KeyCode::Char('k') if plain => KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
            _ => k,
        };
        match self.pick.key(k, area) {
            pick::Outcome::Cancel => Step::Cancel,
            _ => Step::Continue,
        }
    }

    /// A tap on a row ([`Pick::tap`]).
    pub fn tap(&mut self, row: usize) -> Step {
        match self.pick.tap(row) {
            true => self.selected().map_or(Step::Continue, Self::start),
            false => Step::Continue,
        }
    }

    /// The line over the list: each column's name over the columns a row of `w` cells has. It starts
    /// where a row does.
    pub fn header(&self, w: usize) -> String {
        let (nw, f) = self.layout(w);
        let mut line = " ".repeat(NUMBER_W + nw);
        if f.email > 0 {
            line += &format!("{GAP}{:<w$}", "email", w = f.email);
        }
        let mark = " ".repeat(MARK_W);
        let of = |i: usize, used: &str| {
            let share = f.window(i) - f.times[i];
            // the times are named where every window has its own
            let named = f.bar > 0 && f.times[i] > 0;
            format!("{mark}{used:<share$}{:<w$}", if named { " resets" } else { "" }, w = f.times[i])
        };
        (line + &of(0, "5h used") + &of(1, "7d used")).trim_end().to_string()
    }

    /// The title's fact in `w` cells of rows: the email of the account chosen, where it has no column.
    pub fn fact(&self, w: usize) -> String {
        match self.selected() {
            Some(a) if self.email_w() > 0 && fit(w, self.name_w(), self.email_w()).email == 0 => match &a.email {
                Ok(Some(e)) => e.clone(),
                Ok(None) => "no email".into(),
                Err(_) => EMAIL_UNKNOWN.into(),
            },
            _ => WHAT.into(),
        }
    }

    /// Account `i`'s row in `w` cells, selected or not.
    pub fn line(&self, i: usize, sel: bool, w: usize, th: &Theme) -> Line<'static> {
        let Some(a) = self.accounts.get(i) else {
            return Line::default();
        };
        let (nw, f) = self.layout(w);
        // #1846: faint until its claude says whether the folder is logged in
        let name = match a.login {
            None if !sel => Style::new().fg(th.faint),
            _ => chrome::name(th, sel),
        };
        // the digits start the first nine
        let number = if i < 9 { (i + 1).to_string() } else { String::new() };
        let mut spans = vec![
            Span::styled(padded(number, NUMBER_W), Style::new().fg(th.meta)),
            Span::styled(padded(self.g.trunc(&a.name, nw), nw), name),
        ];
        if f.email > 0 {
            spans.push(Span::raw(GAP));
            let email = match &a.email {
                Ok(Some(e)) => self.g.trunc(e, f.email),
                Ok(None) => self.g.dash.to_string(),
                Err(_) => self.g.trunc(EMAIL_UNKNOWN, f.email),
            };
            spans.push(Span::styled(padded(email, f.email), Style::new().fg(th.meta)));
        }
        let login = match &a.login {
            Some(Ok(false)) => Some(("not logged in", th.needs)),
            Some(Err(_)) => Some(("login unknown", th.meta)),
            Some(Ok(true)) | None => None,
        };
        // the words stand where the bars do
        let mark = " ".repeat(MARK_W);
        let instead = |words: &str, c: Color| {
            let room = w.saturating_sub(f.lead(nw) + MARK_W);
            [Span::raw(mark.clone()), Span::styled(self.g.trunc(words, room), Style::new().fg(c))]
        };
        if let Some((words, c)) = login {
            spans.extend(instead(words, c));
            return Line::from(spans);
        }
        match said(a.reading.clone(), a.limit, self.now, self.lines) {
            Said::Open(Some(open), _) => {
                let dim = open.age >= AGED;
                let windows = [open.five, open.week];
                for (i, w) in windows.into_iter().enumerate() {
                    spans.extend(self.window(i, w, dim, f, th));
                }
            }
            s => {
                let c = if matches!(s, Said::Open(None, Some(_))) {
                    th.needs
                } else {
                    th.meta
                };
                spans.extend(instead(&pick::clean(&s.words().unwrap_or_default()), c));
            }
        }
        Line::from(spans)
    }

    /// The cells of window `i`: the mark of a low one, its label, the bar of what is used, the share and the time to its
    /// reset. A window the reading lacks is a track and a dash. `dim`: the reading is [`AGED`] old. Where the layout has
    /// no room for times, a low one says its own in place of the bar.
    fn window(&self, i: usize, w: Option<Window>, dim: bool, f: Fit, th: &Theme) -> Vec<Span<'static>> {
        let label = LABELS[i];
        let meta = Style::new().fg(th.meta);
        let (used, low) = w.map_or((0, false), |w| (w.used, w.low()));
        let c = faded(Style::new().fg(th.limit(used, low)), dim);
        let words = if low { c } else { faded(meta, dim) };
        let mark = if low { format!(" {} ", self.g.warn) } else { " ".repeat(MARK_W) };
        let time = w.filter(|_| low || f.bar > 0 && f.times[i] > 0).map(resets);
        if let (Some(w), Some(time), true) = (w, &time, f.bar == 0 || f.times[i] == 0) {
            let text = padded(format!("{label} {}% {time}", w.used), f.window(i));
            return vec![Span::styled(mark, c), Span::styled(text, c)];
        }
        let (full, free) = self.g.bar(used, f.bar);
        let share = w.map_or(self.g.dash.to_string(), |w| format!("{}%", w.used));
        let time = padded(time.map_or(String::new(), |t| format!(" {t}")), f.times[i]);
        let number = if low { c } else { faded(Style::new().fg(th.value), dim) };
        vec![
            Span::styled(mark, c),
            Span::styled(format!("{label} "), words),
            Span::styled(full, c),
            Span::styled(free, faded(Style::new().fg(th.faint), dim)),
            Span::styled(format!("{}{share:>4}", if f.bar > 0 { " " } else { "" }), number),
            Span::styled(time, words),
        ]
    }
}

/// `s`, dimmed for a reading that is [`AGED`] old.
fn faded(s: Style, dim: bool) -> Style {
    if dim { s.add_modifier(Modifier::DIM) } else { s }
}

fn padded(s: String, w: usize) -> String {
    let n = w.saturating_sub(s.width());
    s + &" ".repeat(n)
}

/// The cells a row has.
fn row_width(area: Rect, p: &Pick) -> usize {
    p.frame(area).cols()
}

/// The key line in `w` columns. Where it is short, the digits go first: the rows have their numbers.
fn hints(w: usize) -> Vec<(String, String)> {
    let mut all = vec![("Enter", "start"), ("1-9", "start"), ("a", "add"), ("?", "keys"), ("esc", "close")];
    if !chrome::hints_fit(&all, w) {
        all.remove(1);
    }
    chrome::pairs(&all)
}

/// The help under `?`.
pub fn help(g: &Glyphs) -> Vec<(String, String)> {
    let r = |k: &str, v: &str| (k.to_string(), v.to_string());
    vec![
        r("", "move"),
        r(&format!("{}  j k  ^N ^P", g.key_updown), "one row"),
        r("PgUp PgDn", "one page"),
        r("Home End", "the first account, the last"),
        r("click", "choose an account; a second click starts Claude as it"),
        r("wheel", "scroll"),
        r("", "act"),
        r("Enter", "start Claude as this account, in a new window"),
        r("1-9", "start Claude as the account with that number"),
        r("a", "add an account: log in to Claude with it"),
        r("", "leave"),
        r("esc  q  ^C", "close"),
        r("?  F1", "this help"),
    ]
}

/// Sets the header and the title for the width drawn, then draws.
pub fn draw(f: &mut Frame, area: Rect, v: &mut View, th: &Theme) -> chrome::Drawn {
    let w = row_width(area, &v.pick);
    (v.pick.header, v.pick.fact) = (v.header(w), v.fact(w));
    let v: &View = v;
    let row = |i: usize, sel: bool, w: usize| v.line(i, sel, w, th);
    let look = Look {
        hints: Some(hints(w)),
        row: Some(&row),
        empty: None,
        ..Default::default()
    };
    let drawn = pick::render_with(f, area, &v.pick, th, &look);
    // under the list, a row between them where there is one: why the chosen account has a mark
    let out = v.selected().filter(|_| v.pick.help.is_none() && !pick::too_small(area));
    if let Some((text, used, dim)) = out.and_then(|a| v.runs_out(a)) {
        let g = pick::geo(area, &v.pick);
        let y = (g.list.y + v.pick.shown.len() as u16 + 1).min(g.part.y);
        let text = v.g.trunc(&format!("{} {text}", v.g.warn), usize::from(g.part.width));
        let st = faded(Style::new().fg(th.limit(used, true)), dim);
        f.render_widget(Line::styled(text, st), Rect { y, height: 1, ..g.part });
    }
    drawn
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
    let mut taps = Taps::default();
    let step = loop {
        v.take_answers(&answers);
        let area = pick::screen(&term);
        v.pick.clamp(area);
        if taps.draw(&mut term, |f| draw(f, f.area(), &mut v, &th)).is_err() {
            break Step::Cancel;
        }
        // while a login is due, wake to draw its answer; else wait for a key as before
        let s = match taps.next(v.checking().then_some(ANSWER_TICK)) {
            Ok(Some(Input::Key(k))) => v.key(k, area),
            Ok(Some(Input::Row(i))) => v.tap(i),
            Ok(Some(Input::Mouse(m))) => {
                v.pick.wheel(m, area);
                Step::Continue
            }
            Ok(_) => Step::Continue,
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
