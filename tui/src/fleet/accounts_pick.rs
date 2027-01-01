//! `cockpit-tui accounts pick`: the accounts picker, in the popup scripts/tm opens on prefix q. A
//! row per account: its number, its name, its login's email, then what is used of its 5-hour and its
//! weekly window, each as a bar and a number, from the account's kept reading (data/accounts.rs), then
//! the limit of one model. A window that is low has a mark. As the picker
//! opens, each folder's claude says whether it is logged in (#1846), and one whose reading is old is asked
//! for its limits (data/accounts/usage.rs). Every row and column has its place from the start, so none moves
//! when an answer comes. A row with nothing to show says why, and the line under the list says what to do for
//! the chosen account. With two accounts or more each row ends with the number of its agents, and a line of
//! its own names those of the chosen one. The screen is pick.rs's with no filter, since its keys are commands. Like the saves
//! picker it writes one action line and the caller (`scripts/tm`) acts on it: `start <name>`, or `add <name>`, or `add` for
//! the next number. A rename happens while it is open, as what was typed stays in its box when it is refused.
use crate::backend::WideCellBackend;
use crate::board::AGED;
use crate::chrome::{self, Input, Taps};
use crate::data::accounts::usage::{FRESH, Model, Why};
use crate::data::accounts::{MAIN, Said, said, shown};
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
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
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
    /// The limit kept for one model ([`model`](crate::data::accounts::usage::model)).
    pub model: Option<Model>,
    /// Whether its limits are being read.
    pub asking: bool,
    /// Why the last ask brought no limits.
    pub why: Option<Why>,
}

/// The Claude agents of this tmux server as the board lists them, or why there is no list: each one's name, and the
/// account that pays for it, none where the board can't tell.
pub type Agents = Result<Vec<(String, Option<String>)>, String>;

/// What the picker needs for an account's new name.
pub struct New<'a> {
    /// The number it gets with no name typed, none when each is taken.
    pub next: Option<u32>,
    /// Why no account can be made with this name.
    pub refused: &'a dyn Fn(&str) -> Option<String>,
    /// Renames the first account to the second name.
    pub rename: &'a dyn Fn(&str, &str) -> Renamed,
}

/// What a rename has to tell, or why nothing has changed.
pub type Renamed = Result<Vec<String>, String>;

/// How the picker ended.
pub enum Ended {
    /// With this exit.
    Exit(i32),
    /// The account with this name was renamed to it, so each row is to be read again, with what to tell.
    Renamed(String, Vec<String>),
}

/// The name that is typed for a new account.
#[derive(Default)]
struct Naming {
    /// The account it is the new name of, none for a new account.
    of: Option<String>,
    text: String,
    /// Why the name was refused, until the next key.
    why: Option<String>,
}

/// How often the picker looks for an answer while one is due (#1846).
const ANSWER_TICK: std::time::Duration = std::time::Duration::from_millis(100);

/// What the claude of the account with this index in the picker answered.
pub enum Answer {
    /// Whether it is logged in (#1846).
    Login(usize, Result<bool, String>),
    /// Its limits are kept, or why not.
    Limits(usize, Result<(), Why>),
}

/// One round of questions: the answers, and the threads that wait for them.
pub struct Round {
    pub answers: Receiver<Answer>,
    pub threads: Vec<std::thread::JoinHandle<()>>,
}

/// What a key or a click asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Continue,
    /// Start claude as the account named, in a new window.
    Start(String),
    /// Add an account with the name typed, or with the next number for none.
    Add(String),
    /// Give the first account the second name.
    Rename(String, String),
    /// It has the name by now, with what to tell.
    Renamed(String, Vec<String>),
    /// Read every account's limits now.
    Ask,
    Cancel,
}

/// The widest a name is drawn: a longer one is cut with an ellipsis.
pub const NAME_MAX: usize = 20;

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

/// The least columns and rows the picker works in: the header, an account, the line under it and the keys.
pub const LEAST: (u16, u16) = (28, 5);

/// The popup's rows beside its accounts, their header and the lines on agents: the line under the list and the blank
/// over it, the keys and the border.
const AROUND: u32 = 5;

/// The popup's columns beside a row: the border, and the two at each side.
const SIDES: usize = 6;

/// The gap before the limit of one model and its cells: its name, its share and the time to its reset.
const MODEL_W: usize = 2 + MODEL_NAME + 5 + 7;

/// The widest a model's name is drawn in its column.
const MODEL_NAME: usize = 6;

/// The cells of a time behind a share: a blank, and `1h59m` at most.
const TIME_W: usize = 6;

/// The gap before the number of an account's agents and its column, as wide as its header.
const AGENTS_W: usize = 2 + AGENTS.len();

/// The header over the number of agents.
const AGENTS: &str = "agents";

/// The room for the two times where there are no bars.
const TIMES_BARE: [usize; 2] = [7, 7];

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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fit {
    pub email: usize,
    pub bar: usize,
    pub times: [usize; 2],
    /// Whether a header names the columns. Else each window has its label in the row.
    pub header: bool,
    /// Whether the limit of one model has a column.
    pub model: bool,
    /// Whether the number of agents has a column, at the row's right end.
    pub agents: bool,
}

impl Fit {
    /// The cells of window `i`: its label where no header has it, the bar and a blank, the share in 4, and the room
    /// for a time.
    fn window(self, i: usize) -> usize {
        let label = if self.header { 0 } else { 3 };
        label + if self.bar > 0 { self.bar + 1 } else { 0 } + 4 + self.times[i]
    }

    /// The cells before the windows: the number and the name, `name_w` wide, and the email's column.
    fn lead(self, name_w: usize) -> usize {
        NUMBER_W + name_w + if self.email > 0 { GAP.len() + self.email } else { 0 }
    }

    /// The cells a row with names `name_w` wide has.
    fn cells(self, name_w: usize) -> usize {
        let beside = [(self.model, MODEL_W), (self.agents, AGENTS_W)];
        let beside: usize = beside.into_iter().filter(|(has, _)| *has).map(|(_, w)| w).sum();
        self.lead(name_w) + 2 * MARK_W + self.window(0) + self.window(1) + beside
    }
}

/// The layout with every column, and the emails whole. `agents`: there is more than one account.
fn whole(email: usize, agents: bool) -> Fit {
    Fit {
        email,
        bar: 10,
        times: TIMES,
        header: true,
        model: true,
        agents,
    }
}

/// The widest layout whose row fits `w` cells, with names `name_w` wide and the longest email `email_w`: every column,
/// with bars of 10 cells, or as many as there is room for, 4 at least, as the share stands beside each. Then none for the
/// model, beside bars of 10 cells, of 5 or none: the line under the list has it. Then the email's is cut at its end, but
/// [`EMAIL_MIN`] wide at least, or the email is in the title. Then no header, no agents' column and no times, the floor, whatever `w` is. It never asks what a reading says, so no column moves
/// when one comes.
pub fn fit(w: usize, name_w: usize, email_w: usize, agents: bool) -> Fit {
    let all = whole(email_w, agents);
    let no_model = Fit { model: false, ..all };
    let bare = Fit {
        bar: 0,
        times: TIMES_BARE,
        ..no_model
    };
    let room = w.saturating_sub(Fit { email: 0, ..bare }.cells(name_w) + GAP.len());
    let cut = Fit {
        email: if room >= EMAIL_MIN { room.min(email_w) } else { 0 },
        ..bare
    };
    let bars = (4..=all.bar).rev().map(|bar| Fit { bar, ..all });
    bars.chain([no_model, Fit { bar: 5, ..no_model }, bare, cut])
        .find(|f| f.cells(name_w) <= w)
        .unwrap_or_default()
}

/// The widest of `names` as the rows show them.
fn name_w<'a>(names: impl Iterator<Item = &'a str>) -> usize {
    names.map(|n| shown(n).width()).max().unwrap_or(0).min(NAME_MAX)
}

/// The columns and rows of the popup that shows `accounts`, each a name and an email, on a terminal of `w` columns:
/// no wider than the columns it has room for, and one too narrow for the header has no row for it.
pub fn wants(accounts: &[(String, Option<String>)], agents: &Agents, w: u32) -> (u32, u32) {
    let email = accounts.iter().filter_map(|(_, e)| Some(e.as_ref()?.width())).max().unwrap_or(0);
    let names = name_w(accounts.iter().map(|(n, _)| n.as_str()));
    let many = accounts.len() > 1;
    let f = fit((w as usize).saturating_sub(SIDES), names, email, many);
    (
        u32::try_from(f.cells(names) + SIDES).unwrap_or(u32::MAX),
        accounts.len() as u32 + AROUND + u32::from(f.header) + u32::from(agent_lines(accounts.len(), agents)),
    )
}

/// The lines on agents under the list of `n` accounts: none for a single one, which has them all. Else the chosen
/// account's, and one for those of no known account when there are any.
fn agent_lines(n: usize, agents: &Agents) -> u16 {
    match agents {
        _ if n < 2 => 0,
        Ok(all) => 1 + u16::from(!of(all, None).is_empty()),
        Err(_) => 1,
    }
}

/// The names of the agents that `account` pays for, or of those of no known account.
fn of<'a>(all: &'a [(String, Option<String>)], account: Option<&str>) -> Vec<&'a str> {
    all.iter()
        .filter(|(_, a)| a.as_deref() == account)
        .map(|(n, _)| n.as_str())
        .collect()
}

/// "2 agents".
fn counted(n: usize) -> String {
    format!("{n} agent{}", if n == 1 { "" } else { "s" })
}

/// `start` and as many of `names` as fit `w` cells, then how many more there are: "Cleanup, Helper, 4 more".
fn listed(start: &str, names: &[&str], w: usize, g: &Glyphs) -> String {
    let line = |n: usize| {
        let more = names.len() - n;
        let more = (more > 0).then(|| format!("{more} more"));
        let all: Vec<String> = names[..n].iter().map(|s| s.to_string()).chain(more).collect();
        format!("{start}{}", all.join(", "))
    };
    let whole = (1..=names.len()).rev().map(line).find(|l| l.width() <= w);
    whole.unwrap_or_else(|| g.trunc(&line(names.len().min(1)), w))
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

/// The time to the reset of `w` alone, 5 cells at most, and nothing for a window that has not begun.
fn resets(w: Window) -> String {
    w.left.map_or(String::new(), fmt_dur)
}

/// The limit of one model in its column: `Fable 42%  4d`.
fn model_cell(m: &Model, g: &Glyphs) -> String {
    let left = m.left.map_or(String::new(), |l| format!("  {}", fmt_dur(l)));
    format!("{} {}%{left}", g.trunc(&m.name, MODEL_NAME), m.used)
}

/// The same as a sentence, for the line under the list.
fn model_said(m: &Model) -> String {
    let left = m.left.map_or(String::new(), |l| format!(", resets in {}", fmt_dur(l)));
    let age = if m.age > FRESH {
        format!(", read {} ago", fmt_dur(m.age))
    } else {
        String::new()
    };
    format!("{} {}% used{left}{age}", m.name, m.used)
}

pub struct View {
    pub pick: Pick,
    accounts: Vec<Account>,
    now: u64,
    lines: Lines,
    g: Glyphs,
    agents: Agents,
    naming: Option<Naming>,
    /// What a rename has to tell. A key takes away the first `told` of it, the ones in sight.
    says: Vec<String>,
    told: usize,
}

impl View {
    /// `accounts` in their order, each reading read at `now` and held against `lines`, and the `agents` on them.
    pub fn new(accounts: Vec<Account>, agents: Agents, now: u64, lines: Lines, g: Glyphs) -> Self {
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
        pick.least = LEAST;
        pick.keys = help(&g);
        let mut v = Self {
            pick,
            accounts,
            now,
            lines,
            g,
            agents,
            naming: None,
            says: vec![],
            told: 0,
        };
        // the header's row decides where the list starts
        v.pick.header = v.header(0);
        v
    }

    fn many(&self) -> bool {
        self.accounts.len() > 1
    }

    fn name_w(&self) -> usize {
        name_w(self.accounts.iter().map(|a| a.name.as_str()))
    }

    /// The names' cells and what else a row of `w` cells has room for. Names that leave no room are cut. Without a header
    /// the room that is left goes to the times of the low windows, the 5-hour one's first.
    fn layout(&self, w: usize) -> (usize, Fit) {
        let nw = self.name_w();
        let mut f = fit(w, nw, self.email_w(), self.many());
        if f.header {
            return (nw, f);
        }
        let nw = nw.min(w.saturating_sub(f.cells(0)).max(NAME_LEAST));
        let left = w.saturating_sub(f.cells(nw));
        f.times[0] = left.min(TIME_W);
        f.times[1] = (left - f.times[0]).min(TIME_W);
        (nw, f)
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
    /// row has no room for. Only a folder that is logged in is asked for its limits.
    pub fn logged(&mut self, i: usize, said: Result<bool, String>) {
        if let Some(a) = self.accounts.get_mut(i) {
            if let Err(why) = &said {
                crate::data::log(&format!("accounts pick: {}: login unknown: {why}", a.name));
            }
            a.asking &= said == Ok(true);
            a.login = Some(said);
        }
    }

    /// Whether an answer is due.
    pub fn checking(&self) -> bool {
        self.accounts.iter().any(|a| a.login.is_none() || a.asking)
    }

    /// Every account as one that is asked now.
    fn ask_all(&mut self) {
        for a in &mut self.accounts {
            (a.login, a.asking, a.why) = (None, true, None);
        }
    }

    /// Each answer that `answers` holds by now, into its row, whose limits `read` reads again. #2018: the channel
    /// closes once every thread of the round has ended, and no answer can come after that, so each row still due
    /// then says that it has none.
    pub fn take_answers(&mut self, answers: &Receiver<Answer>, read: &dyn Fn(&mut Account)) {
        loop {
            match answers.try_recv() {
                Ok(Answer::Login(i, said)) => self.logged(i, said),
                Ok(Answer::Limits(i, said)) => {
                    if let Some(a) = self.accounts.get_mut(i) {
                        (a.asking, a.why) = (false, said.err());
                        read(a);
                    }
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => break,
            }
        }
        for i in 0..self.accounts.len() {
            if self.accounts[i].login.is_none() {
                self.logged(i, Err("the check ended with no answer".into()));
            }
            let a = &mut self.accounts[i];
            if std::mem::take(&mut a.asking) {
                a.why = Some(Why::Failed);
            }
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
        if chrome::too_small(area, LEAST) || self.pick.help.is_some() {
            return match self.pick.key(k, area) {
                pick::Outcome::Cancel => Step::Cancel,
                _ => Step::Continue,
            };
        }
        self.says.drain(..self.told.min(self.says.len()));
        if !self.says.is_empty() {
            return Step::Continue;
        }
        let plain = k.modifiers.difference(KeyModifiers::SHIFT).is_empty();
        let ctrl = |c| k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char(c);
        if let Some(n) = self.naming.as_mut().filter(|_| !ctrl('c')) {
            n.why = None;
            match k.code {
                KeyCode::Enter => {
                    return match &n.of {
                        Some(of) if n.text.is_empty() || *of == n.text => {
                            self.naming = None;
                            Step::Continue
                        }
                        Some(of) => Step::Rename(of.clone(), n.text.clone()),
                        None => Step::Add(n.text.clone()),
                    };
                }
                KeyCode::Esc => self.naming = None,
                KeyCode::Backspace => drop(n.text.pop()),
                _ if ctrl('u') => n.text.clear(),
                KeyCode::Char(c) if plain => n.text.push(c),
                _ => {}
            }
            return Step::Continue;
        }
        let k = match k.code {
            KeyCode::Enter => return self.selected().map_or(Step::Continue, Self::start),
            KeyCode::Char(c @ '1'..='9') if plain => {
                let i = usize::from(c as u8 - b'1');
                return self.accounts.get(i).map_or(Step::Continue, Self::start);
            }
            KeyCode::Char('a') if plain => {
                self.naming = Some(Naming::default());
                return Step::Continue;
            }
            KeyCode::Char('n') if plain => {
                match self.selected().map(|a| a.name.clone()) {
                    Some(name) if name == MAIN => self.says = vec!["main can't be renamed: its folder is Claude Code's own.".into()],
                    of => {
                        self.naming = of.is_some().then(|| Naming { of, ..Default::default() });
                    }
                }
                return Step::Continue;
            }
            KeyCode::Char('r') if plain => return Step::Ask,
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
        match self.naming.is_none() && self.pick.tap(row) {
            true => self.selected().map_or(Step::Continue, Self::start),
            false => Step::Continue,
        }
    }

    /// The line over the list: each column's name over the columns a row of `w` cells has. It starts
    /// where a row does. None where the rows have their labels.
    pub fn header(&self, w: usize) -> String {
        let (nw, f) = self.layout(w);
        if !f.header {
            return String::new();
        }
        let mut line = " ".repeat(NUMBER_W + nw);
        if f.email > 0 {
            line += &format!("{GAP}{:<w$}", "email", w = f.email);
        }
        for (i, label) in LABELS.into_iter().enumerate() {
            let share = f.window(i) - f.times[i];
            // without a bar the label stands over the share's end
            let label = if f.bar > 0 {
                format!("{label:<share$}")
            } else {
                format!("{label:>share$}")
            };
            line += &format!("{}{label}{:<w$}", " ".repeat(MARK_W), " resets", w = f.times[i]);
        }
        if f.model {
            line += "  model";
        }
        if f.agents {
            line = padded(line, w - AGENTS.len()) + AGENTS;
        }
        line.trim_end().to_string()
    }

    /// The title's fact in `w` cells of rows: the email of the account chosen, where it has no column.
    pub fn fact(&self, w: usize) -> String {
        match self.selected() {
            Some(a) if self.email_w() > 0 && fit(w, self.name_w(), self.email_w(), self.many()).email == 0 => match &a.email {
                Ok(Some(e)) => e.clone(),
                Ok(None) => "no email".into(),
                Err(_) => EMAIL_UNKNOWN.into(),
            },
            _ => WHAT.into(),
        }
    }

    /// Account `i`'s row in `w` cells, selected or not: with the number of its agents at its right end.
    pub fn line(&self, i: usize, sel: bool, w: usize, th: &Theme) -> Line<'static> {
        let Some(a) = self.accounts.get(i) else {
            return Line::default();
        };
        let (nw, f) = self.layout(w);
        if !f.agents {
            return self.limits(a, i, sel, w, (nw, f), th);
        }
        let left = w - AGENTS_W;
        let mut line = self.limits(a, i, sel, w, (nw, f), th);
        let gap = " ".repeat(left.saturating_sub(line.width()));
        if let Ok(all) = &self.agents {
            let n = of(all, Some(&a.name)).len();
            let c = if n > 0 { th.value } else { th.faint };
            line.spans.push(Span::styled(format!("{gap}{n:>AGENTS_W$}"), Style::new().fg(c)));
        }
        line
    }

    /// Account `a`'s row of `w` cells without its agents, in the layout `(nw, f)`.
    fn limits(&self, a: &Account, i: usize, sel: bool, w: usize, (nw, f): (usize, Fit), th: &Theme) -> Line<'static> {
        // #1846: faint until its claude says whether the folder is logged in
        let name = match a.login {
            None if !sel => Style::new().fg(th.faint),
            _ => chrome::name(th, sel),
        };
        // the digits start the first nine
        let number = if i < 9 { (i + 1).to_string() } else { String::new() };
        let mut spans = vec![
            Span::styled(padded(number, NUMBER_W), Style::new().fg(th.meta)),
            Span::styled(padded(self.g.trunc(&shown(&a.name), nw), nw), name),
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
        let room = self.reason_w(w);
        let instead = |words: &str, c: Color| [Span::raw(mark.clone()), Span::styled(self.g.trunc(words, room), Style::new().fg(c))];
        if let Some((words, c)) = login {
            spans.extend(instead(words, c));
            return Line::from(spans);
        }
        let meta = Style::new().fg(th.meta);
        let reading = self.g.words("reading…");
        match said(a.reading.clone(), a.limit, self.now, self.lines) {
            Said::Open(Some(open), _) => {
                let dim = open.age >= AGED;
                let windows = [open.five, open.week];
                for (i, w) in windows.into_iter().enumerate() {
                    spans.extend(self.window(i, w, dim, f, th));
                }
                if f.model {
                    let model = a.model.as_ref().map_or(String::new(), |m| model_cell(m, &self.g));
                    let aged = a.model.as_ref().is_some_and(|m| m.age > FRESH);
                    spans.push(Span::styled(padded(format!("{GAP}{model}"), MODEL_W), faded(meta, aged)));
                }
            }
            s @ Said::Open(None, Some(_)) => spans.extend(instead(&s.words().unwrap_or_default(), th.needs)),
            _ if a.asking => spans.extend(instead(&reading, th.meta)),
            s => {
                let words = a.why.map(|w| w.words().to_string()).or_else(|| s.words());
                spans.extend(instead(&pick::clean(&words.unwrap_or_default()), th.meta));
            }
        }
        Line::from(spans)
    }

    /// The cells that a row of `w` has for the reason it shows no limits.
    fn reason_w(&self, w: usize) -> usize {
        let (nw, f) = self.layout(w);
        w.saturating_sub(f.lead(nw) + MARK_W + if f.agents { AGENTS_W } else { 0 })
    }

    /// The line under the list for the chosen account in `w` cells: what to do when its limits could not be read.
    /// Else when a window is used up, and what its row has no column for.
    fn note(&self, w: usize, th: &Theme) -> Line<'static> {
        let Some(a) = self.selected() else { return Line::default() };
        let meta = Style::new().fg(th.meta);
        let open = match said(a.reading.clone(), a.limit, self.now, self.lines) {
            Said::Open(open, _) => open,
            _ => None,
        };
        match (&a.login, a.why) {
            (Some(Ok(false)), _) => return self.cut("Press Enter: Claude starts and asks you to log in.".into(), meta, w),
            (Some(Err(_)), _) => return Line::default(),
            // the row has the reading or no room for the reason, so it is said here
            (_, Some(why)) if open.is_some() || why.words().width() > self.reason_w(w) => {
                return self.cut(format!("{}. {}", why.words(), why.todo()), meta, w);
            }
            (_, Some(why)) => return self.cut(why.todo().into(), meta, w),
            _ => {}
        }
        let (_, f) = self.layout(w);
        let mut rest = vec![];
        if a.asking && open.is_some() {
            rest.push("reading…".into());
        }
        match &a.model {
            Some(m) if !f.model => rest.push(model_said(m)),
            Some(m) if m.age > FRESH => rest.push(format!("{} read {} ago", m.name, fmt_dur(m.age))),
            _ => {}
        }
        if let Some(open) = open.filter(|o| o.age > FRESH) {
            rest.push(format!("read {} ago", fmt_dur(open.age)));
        }
        if let Some(open) = open.filter(|_| !f.header) {
            let low = LABELS.into_iter().zip([open.five, open.week]);
            let low = low.filter_map(|(l, w)| Some((l, w.filter(Window::low)?.left?)));
            rest.extend(low.map(|(l, left)| format!("{l} resets in {}", fmt_dur(left))));
        }
        let rest = self.g.words(&rest.join(" · "));
        let Some((text, used, dim)) = self.runs_out(a) else {
            return self.cut(rest, meta, w);
        };
        let warn = faded(Style::new().fg(th.limit(used, true)), dim);
        let mut line = self.cut(format!("{} {text}", self.g.warn), warn, w);
        let room = w.saturating_sub(line.width());
        if !rest.is_empty() && room > EMAIL_MIN {
            line.spans
                .push(Span::styled(self.g.trunc(&self.g.words(&format!(" · {rest}")), room), meta));
        }
        line
    }

    /// The lines under the list in `w` cells while a name is typed: the name, then why it was refused or what Enter does.
    fn naming(&self, n: &Naming, next: Option<u32>, w: usize, th: &Theme) -> Vec<Line<'static>> {
        // the longest name and the cursor stay whole in the narrowest window
        let asks = match &n.of {
            _ if w < 38 => "Name: ".into(),
            Some(of) => format!("New name of {}: ", self.g.trunc(&shown(of), NAME_MAX)),
            None => "Name of the new account: ".into(),
        };
        let meta = Style::new().fg(th.meta);
        let name = self.g.trunc_left(&pick::clean(&n.text), w.saturating_sub(asks.width() + 1));
        let typed = Line::from(vec![
            Span::styled(asks, meta),
            Span::styled(name, Style::new().fg(th.value)),
            Span::styled(self.g.cursor, Style::new().fg(th.accent)),
        ]);
        let said = match (&n.why, next) {
            (Some(why), _) => format!("{} {why}", self.g.error),
            (None, _) if n.of.is_some() => "No Claude may run on it. Cockpit can't see one in a container or on another computer.".into(),
            (None, Some(next)) if n.text.is_empty() => format!("Enter alone takes the next number, {next}."),
            _ => String::new(),
        };
        let st = chrome::said(th, &said, th.meta);
        std::iter::once(typed).chain(wrapped(&said, w, st)).collect()
    }

    /// The lines on agents under [`note`](View::note), in `w` cells: the names of the chosen account's, with their
    /// number where no column has it, then those of no known account.
    fn agents_said(&self, w: usize, th: &Theme) -> Vec<Line<'static>> {
        if !self.many() {
            return vec![];
        }
        let meta = Style::new().fg(th.meta);
        let all = match &self.agents {
            Ok(all) => all,
            Err(why) => return vec![self.cut(format!("The agents could not be read: {why}"), meta, w)],
        };
        let mut lines = vec![];
        if let Some(a) = self.selected() {
            let names = of(all, Some(&a.name));
            let said = match (self.layout(w).1.agents, names.is_empty()) {
                (true, true) => String::new(),
                (true, false) => listed(&format!("On {}: ", shown(&a.name)), &names, w, &self.g),
                (false, true) => counted(0),
                (false, false) => listed(&format!("{}: ", counted(names.len())), &names, w, &self.g),
            };
            lines.push(self.cut(said, meta, w));
        }
        let unknown = of(all, None);
        if !unknown.is_empty() {
            let start = format!("{}, account unknown: ", counted(unknown.len()));
            lines.push(self.cut(listed(&start, &unknown, w, &self.g), meta, w));
        }
        lines
    }

    fn cut(&self, text: String, st: Style, w: usize) -> Line<'static> {
        Line::from(Span::styled(self.g.trunc(&text, w), st))
    }

    /// The cells of window `i`: the mark of a low one, its label, the bar of what is used, the share and the time to its
    /// reset. A window the reading lacks says `none`: the account has no such limit. `dim`: the reading is [`AGED`] old. Where the layout has
    /// no room for times, a low one says its own in place of the bar.
    fn window(&self, i: usize, w: Option<Window>, dim: bool, f: Fit, th: &Theme) -> Vec<Span<'static>> {
        let label = if f.header { String::new() } else { format!("{} ", LABELS[i]) };
        let Some(w) = w else {
            let text = format!(
                "{}{label}{}none",
                " ".repeat(MARK_W),
                " ".repeat(if f.bar > 0 { f.bar + 1 } else { 0 })
            );
            return vec![Span::styled(padded(text, MARK_W + f.window(i)), Style::new().fg(th.faint))];
        };
        let meta = Style::new().fg(th.meta);
        let (used, low) = (w.used, w.low());
        let c = faded(Style::new().fg(th.limit(used, low)), dim);
        let words = if low { c } else { faded(meta, dim) };
        let mark = if low { format!(" {} ", self.g.warn) } else { " ".repeat(MARK_W) };
        let time = if low || f.header { resets(w) } else { String::new() };
        if low && !f.header {
            let (share, room) = (format!("{label}{used}%"), f.window(i));
            // a time that has no room is said under the list
            let text = format!("{share} {time}");
            let text = padded(if text.width() > room { share } else { text }, room);
            return vec![Span::styled(mark, c), Span::styled(text, c)];
        }
        let (full, free) = self.g.bar(used, f.bar);
        let share = format!("{used}%");
        let time = padded(if time.is_empty() { time } else { format!(" {time}") }, f.times[i]);
        let number = if low { c } else { faded(Style::new().fg(th.value), dim) };
        vec![
            Span::styled(mark, c),
            Span::styled(label, words),
            Span::styled(full, c),
            Span::styled(free, faded(Style::new().fg(th.faint), dim)),
            Span::styled(format!("{}{share:>4}", if f.bar > 0 { " " } else { "" }), number),
            Span::styled(time, words),
        ]
    }
}

/// `text` in lines of `w` cells, all in `st`.
fn wrapped(text: &str, w: usize, st: Style) -> Vec<Line<'static>> {
    let lines = crate::panel::view::wrap(text, w.max(1));
    lines.into_iter().map(|l| Line::from(Span::styled(l, st))).collect()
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
    let mut all = vec![
        ("Enter", "start"),
        ("1-9", "start"),
        ("a", "add"),
        ("n", "rename"),
        ("r", "read again"),
        ("?", "keys"),
        ("esc", "close"),
    ];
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
        r("a", "add an account: type its name, then log in to Claude with it"),
        r("n", "rename this account: its folder moves, so no Claude may run on it"),
        r("r", "read every account's limits and agents again"),
        r("", "leave"),
        r("esc  q  ^C", "close"),
        r("?  F1", "this help"),
    ]
}

/// Sets the header and the title for the width drawn, then draws.
pub fn draw(f: &mut Frame, area: Rect, v: &mut View, next: Option<u32>, th: &Theme) -> chrome::Drawn {
    let w = row_width(area, &v.pick);
    (v.pick.header, v.pick.fact) = (v.header(w), v.fact(w));
    // in a low window the accounts come before the lines on agents, so the chosen row stays in sight
    let rows = usize::from(v.pick.frame(area).body.height).saturating_sub(v.pick.header.lines().count() + 1);
    let free = rows.saturating_sub(v.accounts.len()) as u16;
    v.pick.below = 1 + agent_lines(v.accounts.len(), &v.agents).min(free);
    // what is said takes the place of the lines on agents, and more rows when it needs them
    let over = match &v.naming {
        Some(n) => Some(v.naming(n, next, w, th)),
        None if v.says.is_empty() => None,
        None => {
            // as many whole sentences as fit, and the next key shows the rest
            let mut lines = vec![];
            v.told = 0;
            for s in &v.says {
                let more = wrapped(s, w, Style::new().fg(th.value));
                if v.told > 0 && lines.len() + more.len() > rows {
                    break;
                }
                lines.extend(more);
                v.told += 1;
            }
            Some(lines)
        }
    };
    if let Some(lines) = &over {
        v.pick.below = v.pick.below.max(lines.len().min(rows) as u16).max(2);
    }
    v.pick.clamp(area);
    let v: &View = v;
    let row = |i: usize, sel: bool, w: usize| v.line(i, sel, w, th);
    let look = Look {
        hints: Some(match v.naming {
            Some(Naming { of: Some(_), .. }) => chrome::pairs(&[("Enter", "rename"), ("esc", "back")]),
            Some(_) => chrome::pairs(&[("Enter", "add"), ("esc", "back")]),
            None if v.told < v.says.len() => chrome::pairs(&[("any key", "more")]),
            None => hints(w),
        }),
        row: Some(&row),
        empty: None,
        ..Default::default()
    };
    let drawn = pick::render_with(f, area, &v.pick, th, &look);
    // under the list, a row between them where there is one
    if v.pick.help.is_none() && !chrome::too_small(area, LEAST) {
        let g = pick::geo(area, &v.pick);
        let y = (g.list.y + v.pick.shown.len() as u16 + 1).min(g.part.y);
        let w = usize::from(g.part.width);
        let lines = match over {
            Some(lines) => lines,
            None => std::iter::once(v.note(w, th)).chain(v.agents_said(w, th)).collect(),
        };
        for (line, y) in lines.into_iter().zip(y..g.part.bottom()) {
            f.render_widget(line, Rect { y, height: 1, ..g.part });
        }
    }
    drawn
}

/// The picker on `accounts`, then its action, written as the saves picker writes its own: to
/// `COCKPIT_ACTION`'s file, else stdout. Exit 0 with an action written, 1 for a cancel (nothing
/// written), 2 with no terminal, 3 when the action could not be written. `open` opens the screen
/// ([`pick::open_screen`]) before anything else. `ask` starts a [`Round`] of questions once it is open,
/// so a picker that cannot draw asks no claude (#1846): each account's login, then its limits, where an
/// account says [`asking`](Account::asking). r asks for all of them. `read` reads an account's kept limits
/// again, and `agents` the agents, before the screen opens and with r. `told` is an account that is chosen from the start, and what to tell. The flag given to `ask` turns as the picker ends, and its threads are waited for, so no claude stays.
pub fn run(
    accounts: Vec<Account>,
    open: impl FnOnce() -> Result<Terminal<WideCellBackend<std::fs::File>>, i32>,
    ask: impl Fn(Vec<bool>, Arc<AtomicBool>) -> Round,
    read: impl Fn(&mut Account),
    agents: impl Fn() -> Agents,
    new: &New,
    told: Option<(String, Vec<String>)>,
) -> Ended {
    let first = agents();
    let mut term = match open() {
        Ok(t) => t,
        Err(c) => return Ended::Exit(c),
    };
    let file = std::env::var("COCKPIT_ACTION").ok().filter(|f| !f.is_empty());
    let th = Theme::load();
    let mut v = View::new(accounts, first, crate::data::sessions::now(), crate::data::warn_lines(), th.g);
    if let Some((name, says)) = told {
        v.pick.sel = v.accounts.iter().position(|a| a.name == name).unwrap_or(0);
        v.says = says;
    }
    let mut ended = Arc::new(AtomicBool::new(false));
    let due = |v: &View| v.accounts.iter().map(|a| a.asking).collect();
    let mut round = ask(due(&v), ended.clone());
    let mut taps = Taps::default();
    let step = loop {
        v.now = crate::data::sessions::now();
        v.take_answers(&round.answers, &read);
        let area = pick::screen(&term);
        v.pick.clamp(area);
        if taps.draw(&mut term, |f| draw(f, f.area(), &mut v, new.next, &th)).is_err() {
            break Step::Cancel;
        }
        // while an answer is due, wake to draw it; else wait for a key as before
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
        match s {
            Step::Continue => {}
            Step::Ask if v.checking() => {}
            Step::Ask => {
                v.ask_all();
                v.agents = agents();
                round = ask(due(&v), ended.clone());
            }
            Step::Add(name) => match (new.refused)(&name).filter(|_| !name.is_empty()) {
                Some(why) => {
                    v.naming = Some(Naming {
                        text: name,
                        why: Some(why),
                        of: None,
                    })
                }
                None => break Step::Add(name),
            },
            Step::Rename(of, name) => {
                // the picker's own questions run a claude on the account's folder
                ended.store(true, Ordering::SeqCst);
                for t in std::mem::take(&mut round.threads) {
                    let _ = t.join();
                }
                match (new.rename)(&of, &name) {
                    Ok(says) => break Step::Renamed(name, says),
                    Err(why) => {
                        v.naming = Some(Naming {
                            of: Some(of),
                            text: name,
                            why: Some(why),
                        });
                        ended = Arc::new(AtomicBool::new(false));
                        round = ask(due(&v), ended.clone());
                    }
                }
            }
            s => break s,
        }
    };
    ended.store(true, Ordering::SeqCst);
    drop(term);
    crate::backend::restore(crate::backend::Screen::Tty, false);
    for t in round.threads {
        let _ = t.join();
    }
    let line = match step {
        Step::Start(name) => format!("start {name}"),
        Step::Add(name) => format!("add {name}").trim_end().to_string(),
        Step::Renamed(name, says) => return Ended::Renamed(name, says),
        Step::Continue | Step::Ask | Step::Cancel | Step::Rename(..) => return Ended::Exit(1),
    };
    let exit = match emit(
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
    };
    Ended::Exit(exit)
}
