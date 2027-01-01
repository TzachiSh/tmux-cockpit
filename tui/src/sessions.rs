//! `cockpit-tui sessions`: the tmux session picker (#245). Rows are sessions;
//! the screen is pick.rs's, with its own row, footer and help. Like the board it
//! never mutates: it prints one action line and the caller (scripts/tm) acts.
//!
//! The action line is `<verb> <target>`, the target a tmux id (`$N`) or `-`. What
//! is free-form travels beside it: `$COCKPIT_ACTION.text` carries a new name,
//! `$COCKPIT_ACTION.expect` the session name the person was shown, for the caller
//! to check against the live name before it kills or renames. Only `switch`
//! needs no side file, so only `switch` works with `COCKPIT_ACTION` unset.
use crate::board::{self, Answer};
use crate::chrome::{self, Input, Shell, Taps};
use crate::data::sessions::{self, Ends, Sess};
use crate::data::{State, WAITS_FOR_YOU, fmt_age, plural};
use crate::kill::{self, Ask};
use crate::panel::view::wrap;
use crate::pick::{self, Look, Pick};
use crate::theme::{Glyphs, Theme};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use std::cell::OnceCell;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::mpsc;
use std::time::Duration;
use unicode_width::UnicodeWidthStr;

/// What the search line asks for while a session is renamed.
const NEW_NAME: &str = "New name";
const GONE: &str = "that session is gone";

const USAGE: &str = "cockpit-tui sessions [--needs] [--current $N]";
const REFRESH: Duration = Duration::from_secs(2);
/// Columns before the name: digit, state glyph and their spaces.
const LEAD: usize = 4;
/// Before a waiting session's age in the widest rows (#225).
const WAITING: &str = "waiting ";
/// After the name of your own session.
const HERE: &str = " (here)";

/// A row of the list after its name.
struct Cells {
    agents: String,
    windows: String,
    /// another client is on it
    others: bool,
    waits: bool,
    age: String,
}

/// How wide the columns after the names are ([`View::cols`]).
#[derive(Default)]
struct Cols {
    agents: usize,
    windows: usize,
    /// a row has the sign of another client
    others: bool,
    age: usize,
    /// a waiting session's age says "waiting "
    label: bool,
    /// how many of the two counts are shown: the agents, then the windows
    counts: usize,
}

pub struct Args {
    pub needs: bool,
    pub current: Option<String>,
}

pub fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut a = Args {
        needs: false,
        current: None,
    };
    let mut it = args.iter();
    while let Some(x) = it.next() {
        match x.as_str() {
            "--needs" => a.needs = true,
            "--current" => {
                let v = it.next().ok_or("--current needs a session id like $3")?;
                if !sessions::is_sid(v) {
                    return Err(format!("--current wants a session id like $3, not {v}"));
                }
                a.current = Some(v.clone());
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(a)
}

/// What the person chose. `line` is the action line without its newline.
#[derive(Debug, PartialEq, Eq)]
pub struct Act {
    pub line: String,
    pub text: Option<String>,
    pub expect: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Continue,
    /// Read what a kill of this session ends ([`sessions::ends`]) off the key loop, and give it to
    /// [`View::looked`] with this number (#2978).
    Look(u64, String),
    Act(Act),
    Cancel,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Mode {
    Normal,
    /// ^X was pressed on this session: a question in the list's place names what dies.
    Armed {
        id: String,
        /// as drawn
        name: String,
        /// as tmux has it: what `.expect` carries
        raw: String,
        /// The agents that end with it, once read: no key says yes before that (#2978).
        ends: Option<Ends>,
        /// The yes came, and they are read again: more or other ones ask once more.
        sure: bool,
        /// The row of the yes is lit, not "No, go back".
        lit: bool,
        /// The question is not the one the yes was to.
        changed: bool,
    },
    Rename {
        id: String,
        old: String,
        raw: String,
        buf: String,
    },
}

pub struct View {
    pub pick: Pick,
    pub sess: Vec<Sess>,
    cur: Option<String>,
    needs: bool,
    /// `--needs` found a session waiting or failed, so the view is only those.
    only: bool,
    mode: Mode,
    pub note: Option<String>,
    carry: bool,
    /// The last read's number.
    look: u64,
    now: u64,
    g: Glyphs,
}

fn rows(v: &[Sess]) -> Vec<pick::Row> {
    v.iter()
        .map(|s| pick::Row {
            key: s.id.clone().into_bytes(),
            text: pick::clean(&s.name),
        })
        .collect()
}

impl View {
    /// `carry`: a place for the text and expect files, i.e. `COCKPIT_ACTION` is set.
    pub fn new(fresh: Vec<Sess>, a: &Args, carry: bool, now: u64, g: Glyphs) -> Self {
        let (mut v, only) = if a.needs { sessions::needs(fresh) } else { (fresh, false) };
        sessions::order(&mut v, a.current.as_deref(), now);
        let mut pick = Pick::new(
            rows(&v),
            &pick::Opts {
                title: "Sessions".into(),
                fact: String::new(),
                header: String::new(),
                preview: None,
                copy: false,
            },
            Some(String::new()),
        );
        pick.list_pct = 55;
        Self {
            pick,
            sess: v,
            cur: a.current.clone(),
            needs: a.needs,
            only,
            mode: Mode::Normal,
            note: None,
            carry,
            look: 0,
            now,
            g,
        }
    }

    /// A refresh: states and ages move, the order does not. A session that went
    /// takes an armed kill with it. A rename stays until `Enter` or `esc`: closed by
    /// itself, the rest of the typed name would be keys of the list (#3435).
    pub fn refresh(&mut self, fresh: Vec<Sess>, now: u64, area: Rect) {
        let ids: Vec<String> = self.sess.iter().map(|s| s.id.clone()).collect();
        self.sess = sessions::freeze(&ids, fresh, self.needs && self.only);
        self.now = now;
        self.pick.set_rows(rows(&self.sess), area);
        if self.gone() {
            if matches!(self.mode, Mode::Armed { .. }) {
                self.leave();
            }
            self.refuse(GONE);
        }
    }

    /// Whether the session of the kill or the rename went.
    fn gone(&self) -> bool {
        match &self.mode {
            Mode::Armed { id, .. } | Mode::Rename { id, .. } => !self.sess.iter().any(|s| s.id == *id),
            Mode::Normal => false,
        }
    }

    fn leave(&mut self) {
        self.mode = Mode::Normal;
        self.pick.entry = None;
    }

    pub fn selected(&self) -> Option<&Sess> {
        let &i = self.pick.shown.get(self.pick.sel)?;
        self.sess.iter().find(|s| s.id.as_bytes() == self.pick.rows[i].key)
    }

    fn mine(&self, s: &Sess) -> bool {
        self.cur.as_deref() == Some(s.id.as_str())
    }

    fn refuse(&mut self, why: &str) -> Step {
        self.note = Some(format!("{} {why}", self.g.error));
        Step::Continue
    }

    fn switch(s: &Sess) -> Step {
        Step::Act(Act {
            line: format!("switch {}", s.id),
            text: None,
            expect: None,
        })
    }

    fn create(&mut self) -> Step {
        let name = sessions::clean_name(&self.pick.query);
        if name.is_empty() {
            return self.refuse("type a name first");
        }
        if !self.carry {
            return self.refuse("creating needs COCKPIT_ACTION");
        }
        Step::Act(Act {
            line: "new-session -".into(),
            text: Some(name),
            expect: None,
        })
    }

    fn arm(&mut self) -> Step {
        let Some(s) = self.selected() else { return Step::Continue };
        let (id, name, raw, mine) = (s.id.clone(), pick::clean(&s.name), s.name.clone(), self.mine(s));
        if mine {
            return self.refuse(&format!("{name} is your own session: detach, or kill it from another"));
        }
        if !self.carry {
            return self.refuse("killing needs COCKPIT_ACTION");
        }
        self.look += 1;
        self.mode = Mode::Armed {
            id: id.clone(),
            name,
            raw,
            ends: None,
            sure: false,
            lit: false,
            changed: false,
        };
        Step::Look(self.look, id)
    }

    /// The answer to read number `n`: the question, or the kill when the yes came and the
    /// same agents and windows end with the session, and as many windows stay, as the question said.
    /// When neither read got a list, the question said that cockpit cannot tell, and the yes is to that.
    /// One for a kill called off is dropped.
    pub fn looked(&mut self, n: u64, new: Ends) -> Step {
        let Mode::Armed {
            id,
            raw,
            ends,
            sure,
            lit,
            changed,
            ..
        } = &mut self.mode
        else {
            return Step::Continue;
        };
        if n != self.look {
            return Step::Continue;
        }
        if *sure && ends.as_ref() == Some(&new) {
            return Step::Act(Act {
                line: format!("kill-session {id}"),
                text: None,
                expect: Some(raw.clone()),
            });
        }
        (*ends, *sure, *lit, *changed) = (Some(new), false, false, *sure);
        Step::Continue
    }

    fn rename(&mut self) -> Step {
        let Some(s) = self.selected() else { return Step::Continue };
        let (id, old, raw) = (s.id.clone(), pick::clean(&s.name), s.name.clone());
        if !self.carry {
            return self.refuse("renaming needs COCKPIT_ACTION");
        }
        self.pick.entry = Some((NEW_NAME, old.clone()));
        self.mode = Mode::Rename {
            id,
            old: old.clone(),
            raw,
            buf: old,
        };
        Step::Continue
    }

    fn rename_key(&mut self, k: KeyEvent) -> Step {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let gone = self.gone();
        let Mode::Rename { id, old, raw, buf } = &mut self.mode else {
            return Step::Continue;
        };
        match k.code {
            KeyCode::Esc => {
                self.leave();
                return Step::Continue;
            }
            KeyCode::Enter => {
                let (id, old, raw, new) = (id.clone(), old.clone(), raw.clone(), sessions::clean_name(buf));
                self.leave();
                if gone {
                    return self.refuse(GONE);
                }
                if new.is_empty() || new == old {
                    return self.refuse("the name is empty or unchanged");
                }
                return Step::Act(Act {
                    line: format!("rename-session {id}"),
                    text: Some(new),
                    expect: Some(raw),
                });
            }
            KeyCode::Backspace => {
                buf.pop();
            }
            KeyCode::Char('u') if ctrl => buf.clear(),
            KeyCode::Char(c) if k.modifiers.difference(KeyModifiers::SHIFT).is_empty() => buf.push(c),
            _ => {}
        }
        self.pick.entry = Some((NEW_NAME, buf.clone()));
        if gone { self.refuse(GONE) } else { Step::Continue }
    }

    /// `tapped`: it came from a tap on its hint.
    pub fn key(&mut self, k: KeyEvent, tapped: bool, area: Rect) -> Step {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        if ctrl && k.code == KeyCode::Char('c') {
            return Step::Cancel;
        }
        if pick::too_small(area) || self.pick.help.is_some() {
            return match self.pick.key(k, area) {
                pick::Outcome::Cancel => Step::Cancel,
                _ => Step::Continue,
            };
        }
        self.note = None;
        match self.mode.clone() {
            Mode::Armed { .. } => return self.answer(k, tapped, area),
            Mode::Rename { .. } => return self.rename_key(k),
            Mode::Normal => {}
        }
        match k.code {
            KeyCode::Enter if alt => return self.create(),
            KeyCode::Enter => {
                return match self.selected() {
                    Some(s) => Self::switch(s),
                    None if self.pick.query.is_empty() => Step::Continue,
                    None => self.create(),
                };
            }
            KeyCode::Char('x') if ctrl => return self.arm(),
            KeyCode::F(2) => return self.rename(),
            KeyCode::Char(c @ '1'..='9') if self.pick.query.is_empty() && k.modifiers.difference(KeyModifiers::SHIFT).is_empty() => {
                return match self.sess.iter().find(|s| s.num == Some(c)) {
                    Some(s) => Self::switch(s),
                    None => self.refuse(&format!("no session here has the number {c}")),
                };
            }
            _ => {}
        }
        match self.pick.key(k, area) {
            pick::Outcome::Cancel => Step::Cancel,
            _ => Step::Continue,
        }
    }

    /// A key while the kill's question stands. It has the board's keys, and none goes to the search.
    fn answer(&mut self, k: KeyEvent, tapped: bool, area: Rect) -> Step {
        let rows = self.rows(area);
        let Mode::Armed { id, lit, sure, .. } = &mut self.mode else {
            return Step::Continue;
        };
        match board::confirm_key(k, rows.map(usize::from)) {
            // a tap on the yes of the key line lights the row first, as one on the row does
            Some(Answer::Yes) if tapped && !*lit => *lit = true,
            Some(Answer::Yes) => {
                *sure = true;
                self.look += 1;
                return Step::Look(self.look, id.clone());
            }
            Some(Answer::Move(yes)) => *lit = yes,
            Some(Answer::Back) => self.mode = Mode::Normal,
            Some(Answer::Help) => self.pick.help = Some(0),
            Some(Answer::Close) => return Step::Cancel,
            None => {}
        }
        Step::Continue
    }

    /// A tap on row `i` of the question: the first one lights it, as a kill can't be undone.
    fn answered(&mut self, i: usize, area: Rect) -> Step {
        let (Some(was), Mode::Armed { lit, .. }) = (self.rows(area), &mut self.mode) else {
            return Step::Continue;
        };
        *lit = i == 1;
        if was != *lit {
            return Step::Continue;
        }
        self.answer(KeyCode::Enter.into(), true, area)
    }

    /// A tap on a row ([`Pick::tap`]).
    pub fn tap(&mut self, row: usize) -> Step {
        if self.mode == Mode::Normal
            && self.pick.tap(row)
            && let Some(s) = self.selected()
        {
            return Self::switch(s);
        }
        Step::Continue
    }

    pub fn mouse(&mut self, m: MouseEvent, area: Rect) {
        if self.mode == Mode::Normal {
            self.pick.wheel(m, area);
        }
    }

    /// The agents that wait for you, failed or run. None beside a note.
    fn counts(&self) -> Vec<(State, usize)> {
        let many = |s| self.sess.iter().filter(|x| x.state() == Some(s)).count();
        let all = [State::NeedsInput, State::Error, State::Running, State::Behind].map(|s| (s, many(s)));
        all.into_iter().filter(|(_, n)| *n > 0 && self.note.is_none()).collect()
    }

    /// The line under the search: a note, else what the list has. [`Self::counts`] stand after it.
    pub fn header(&self) -> String {
        if let Some(n) = &self.note {
            return n.clone();
        }
        let n = plural(self.sess.len(), "session");
        let dot = self.g.dot;
        let says = match (self.needs, self.only) {
            (true, true) => WAITS_FOR_YOU.to_string(),
            (true, false) => format!("nothing is {WAITS_FOR_YOU} {dot} {n}"),
            _ => n,
        };
        if self.counts().is_empty() { says } else { format!("{says} {dot}") }
    }

    /// What an armed kill asks, or what it waits for.
    fn question(&self) -> Option<Ask> {
        let Mode::Armed { id, name, ends, .. } = &self.mode else {
            return None;
        };
        let s = self.sess.iter().find(|s| s.id == *id);
        Some(match (s, ends) {
            (Some(s), Some(ends)) if !self.reading() => kill::session(s, ends, s.attached > 0),
            _ => kill::session_named(name),
        })
    }

    /// The question's text, or what stands there while it is read.
    fn says(&self, a: &Ask) -> String {
        match &self.mode {
            _ if self.reading() => "Checking what runs in it ...".into(),
            Mode::Armed { changed: true, .. } => format!("{}{}", kill::CHANGED, a.say()),
            _ => a.say(),
        }
    }

    /// Whether the yes is lit, where `area` shows the rows to answer. `None` while the question is read, and
    /// where all of it has no room: nothing says yes then.
    fn rows(&self, area: Rect) -> Option<bool> {
        let (Mode::Armed { lit, .. }, Some(a)) = (&self.mode, self.question()) else {
            return None;
        };
        let there = !self.reading() && chrome::choice_fits(&self.g, &self.says(&a), &a.lost, 2, self.pick.frame(area).body);
        there.then_some(*lit)
    }

    /// Whether an armed kill waits on a read.
    fn reading(&self) -> bool {
        matches!(self.mode, Mode::Armed { ends: None, .. } | Mode::Armed { sure: true, .. })
    }

    /// The windows with their state, and the question a waiting one asks. Then where the marks of the states are.
    pub fn preview(&self, th: &Theme, width: usize) -> (String, Vec<(u16, u16, Color)>) {
        let Some(s) = self.selected() else { return Default::default() };
        let mut marks = vec![];
        let mut out = vec![format!("{} {} {}", pick::clean(&s.name), th.g.dot, plural(s.wins.len(), "window"))];
        for w in &s.wins {
            let idx = w.idx.to_string();
            let (glyph, word) = if w.agents == 0 {
                (" ", "no agent".to_string())
            } else {
                let (glyph, c) = crate::data::sessions::sign(&[w], w.state, th, crate::data::sessions::now());
                marks.push((out.len() as u16, idx.width() as u16 + 2, c));
                (glyph, board::state_word(w.state).to_string())
            };
            let current = if w.active { " (current)" } else { "" };
            out.push(format!(" {idx} {glyph} {}{current} {word}", pick::clean(&w.name)));
            for l in wrap(&pick::clean(&w.ask), width.saturating_sub(6).max(8)).into_iter().take(3) {
                out.push(format!("      {l}"));
            }
        }
        (out.join("\n"), marks)
    }

    /// The footer's hints for the mode.
    fn hints(&self, area: Rect) -> Vec<(String, String)> {
        let h = |k: &str, v: &str| (k.to_string(), v.to_string());
        let e = "Enter";
        match &self.mode {
            Mode::Armed { .. } => board::confirm_hints(&self.g, "kill", "back", self.rows(area).map(usize::from)),
            Mode::Rename { .. } if self.gone() => vec![h("esc", "back")],
            Mode::Rename { .. } => vec![h(e, "rename"), h("esc", "back")],
            Mode::Normal if self.pick.shown.is_empty() && !self.pick.query.is_empty() => {
                vec![h(e, "create"), h("F1", "keys"), h("esc", "close")]
            }
            Mode::Normal => {
                let mut v = vec![h(e, "open")];
                if self.carry {
                    v.push(h("^X", "kill"));
                    v.push(h("F2", "rename"));
                }
                v.extend([h(self.g.key_updown, "move"), h("F1", "keys"), h("esc", "close")]);
                v
            }
        }
    }

    pub fn help(&self) -> Vec<(String, String)> {
        if matches!(self.mode, Mode::Armed { .. }) {
            return board::confirm_help_rows(false);
        }
        let r = |k: &str, v: &str| (k.to_string(), v.to_string());
        let g = &self.g;
        vec![
            r("", "type"),
            r("any key", "adds to the search, also j k q and ?"),
            r(&format!("{}  ^U", g.key_bksp), "delete a letter, clear the search"),
            r("", "move"),
            r(&format!("{}  ^N ^P", g.key_updown), "one row"),
            r("1-9", "open the session with that number, while the search is empty"),
            r("click", "choose a session; a second click opens it"),
            r("", "act"),
            r("Enter", "open the session; with none found, create one with the name you typed"),
            r("alt-Enter", "create a session with the name you typed, also when one is found"),
            r("^X", "kill the session; it asks first"),
            r("F2", "rename the session; Enter keeps the new name, esc goes back"),
            r("", "leave"),
            r("esc  ^C", "close"),
            r("F1", "this help"),
        ]
    }

    /// What the columns after the names say of session `s`.
    fn cells(&self, s: &Sess, th: &Theme) -> Cells {
        let here = self.mine(s);
        let agents = s.agents();
        // #225: a waiting session's age is how long it has waited, not since it was used
        let wait = s.wait(self.now).filter(|_| !here);
        Cells {
            agents: if agents == 0 {
                th.g.dash.to_string()
            } else {
                plural(agents, "agent")
            },
            windows: plural(s.wins.len(), "window"),
            others: s.attached > usize::from(here),
            waits: wait.is_some(),
            age: if here {
                String::new()
            } else {
                fmt_age(wait.unwrap_or_else(|| s.age(self.now)))
            },
        }
    }

    /// The columns after the names, each as wide as its longest text, so the names have the rest of `w`. The
    /// windows and the label "waiting " stand only where they cut no name, and the agents where a name has 10 cells.
    /// An age has room for `10s` also while each is `9s`, so the columns stay in place as time goes on.
    fn cols(&self, w: usize, th: &Theme) -> Cols {
        let all: Vec<Cells> = self.sess.iter().map(|s| self.cells(s, th)).collect();
        let widest = |of: fn(&Cells) -> &String| all.iter().map(|c| of(c).width()).max().unwrap_or(0);
        let mut c = Cols {
            agents: widest(|c| &c.agents),
            windows: widest(|c| &c.windows),
            others: all.iter().any(|c| c.others),
            ..Default::default()
        };
        let waits = all.iter().filter(|c| c.waits).map(|c| WAITING.len() + c.age.width().max(3)).max();
        let age = widest(|c| &c.age).max(3);
        let labelled = waits.map_or(age, |n| n.max(age));
        let name = |s: &Sess| pick::clean(&s.name).width() + if self.mine(s) { HERE.len() } else { 0 };
        let name = self.sess.iter().map(name).max().unwrap_or(0);
        let last = |age: usize| LEAD + 1 + 2 * usize::from(c.others) + age;
        let (one, both) = (c.agents + 2, c.agents + c.windows + 4);
        c.label = waits.is_some() && w >= last(labelled) + both + name;
        c.age = if c.label { labelled } else { age };
        c.counts = match () {
            () if w >= last(c.age) + both + name => 2,
            () if w >= last(c.age) + one + 10 => 1,
            () => 0,
        };
        c
    }

    fn line(&self, i: usize, sel: bool, w: usize, cols: &Cols, th: &Theme) -> Line<'static> {
        let s = &self.sess[i];
        let here = self.mine(s);
        let meta = Style::new().fg(th.meta);
        let (glyph, gc) = s.sign(th, crate::data::sessions::now()).unwrap_or((" ", th.meta));
        let digit = s.num.unwrap_or(' ');
        let c = self.cells(s, th);
        let att = match (cols.others, c.others) {
            (false, _) => "",
            (_, true) if th.g.ascii => "@ ",
            (_, true) => "◉ ",
            _ => "  ",
        };
        let age = if cols.label && c.waits {
            format!("{WAITING}{}", c.age)
        } else {
            c.age
        };
        let mut right = format!("{att}{age:>0$}", cols.age);
        if cols.counts > 1 {
            right = format!("{:<1$}  {right}", c.windows, cols.windows);
        }
        if cols.counts > 0 {
            right = format!("{:<1$}  {right}", c.agents, cols.agents);
        }
        let room = w.saturating_sub(LEAD + right.width() + 1);
        let tag = if here { HERE } else { "" };
        let name = th.g.trunc(&pick::clean(&s.name), room.saturating_sub(tag.len()).max(1));
        let used = LEAD + name.width() + tag.len();
        let pad = w.saturating_sub(used + right.width());
        Line::from(vec![
            Span::styled(format!("{digit} "), meta),
            Span::styled(glyph, Style::new().fg(gc)),
            Span::raw(" "),
            Span::styled(name, chrome::name(th, sel)),
            Span::styled(tag, meta),
            Span::raw(" ".repeat(pad)),
            Span::styled(right, meta),
        ])
    }
}

/// Syncs what depends on the selection and the mode, then draws. Under the floor the card hides
/// what an armed kill asks, so the kill is called off there, whatever comes next (#2977).
pub fn draw(f: &mut Frame, area: Rect, v: &mut View, th: &Theme) -> chrome::Drawn {
    if pick::too_small(area) && matches!(v.mode, Mode::Armed { .. }) {
        v.mode = Mode::Normal;
    }
    v.pick.keys = v.help();
    if let Some(a) = v.question().filter(|_| v.pick.help.is_none()) {
        let title = a.title();
        let shell = Shell {
            title: Some((&title, chrome::Fact::Name(&a.fact))),
            hints: v.hints(area),
            count: String::new(),
        };
        let mut drawn = shell.draw(f, area, th);
        let yes = chrome::Answer {
            text: &a.yes,
            ..Default::default()
        };
        let lit = v.rows(area).map(usize::from);
        let ask = chrome::Choice {
            say: &v.says(&a),
            lost: &a.lost,
            rows: &[chrome::NO, yes],
            lit,
        };
        chrome::choice(f, area, v.pick.frame(area).body, th, &ask, &mut drawn);
        return drawn;
    }
    v.pick.header = v.header();
    // after the header, whose rows the list gives up: a tap counts from the rows drawn here
    v.pick.clamp(area);
    let pw = pick::geo(area, &v.pick).preview.map_or(0, |r| r.width as usize);
    let (text, marks) = v.preview(th, pw);
    (v.pick.preview, v.pick.marks) = (Some(text), marks);
    let cols = OnceCell::new();
    let row = |i: usize, sel: bool, w: usize| v.line(i, sel, w, cols.get_or_init(|| v.cols(w, th)), th);
    let look = Look {
        chips: false,
        hints: Some(v.hints(area)),
        row: Some(&row),
        note: v.note.is_some(),
        counts: v.counts(),
        empty: Some(if v.pick.query.is_empty() {
            "No sessions yet. Type a name, and Enter creates it.".into()
        } else if v.carry {
            format!("No session has \"{}\". Enter creates it.", v.pick.query)
        } else {
            format!("No session has \"{}\". ^U clears the search.", v.pick.query)
        }),
    };
    pick::render_with(f, area, &v.pick, th, &look)
}

/// Created fresh and never followed, mode 0600: a planted file or link in
/// the action's directory must not take the write.
fn fresh(p: &str, body: &str) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(0o600)
        .open(p)?;
    f.write_all(body.as_bytes())
}

/// The side files first, the action line last, so the caller never reads a
/// line whose text is not there yet. Without `COCKPIT_ACTION` only `switch`
/// has anywhere to go: stdout.
pub fn emit(a: &Act, file: Option<&str>) -> std::io::Result<()> {
    let Some(f) = file else {
        crate::out::line(&a.line);
        return Ok(());
    };
    if let Some(t) = &a.text {
        fresh(&format!("{f}.text"), &format!("{t}\n"))?;
    }
    if let Some(e) = &a.expect {
        fresh(&format!("{f}.expect"), &format!("{e}\n"))?;
    }
    fresh(f, &format!("{}\n", a.line))
}

/// Exit 0 with an action written, 1 for a cancel (nothing written), 2 for a bad
/// argument, no terminal or no tmux, 3 when the action could not be written.
pub fn main(args: &[String]) -> i32 {
    let a = match parse_args(args) {
        Ok(a) => a,
        Err(e) => {
            crate::out::err_line(format_args!("cockpit-tui: sessions: {e}\n{USAGE}"));
            return 2;
        }
    };
    let file = std::env::var("COCKPIT_ACTION").ok().filter(|f| !f.is_empty());
    let first = match sessions::fetch() {
        Ok(first) => first,
        Err(why) => {
            crate::out::err_line(format_args!("cockpit-tui: sessions: {why}"));
            return 2;
        }
    };
    let th = Theme::load();
    let mut v = View::new(first, &a, file.is_some(), sessions::now(), th.g);
    let mut term = match pick::open_screen("sessions") {
        Ok(t) => t,
        Err(c) => return c,
    };
    // The fetch forks tmux, so it runs here and never on the key thread.
    let (tx, rx) = mpsc::channel();
    let (stop, parked) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        while let Err(mpsc::RecvTimeoutError::Timeout) = parked.recv_timeout(REFRESH) {
            if let Ok(s) = sessions::fetch()
                && tx.send(s).is_err()
            {
                return;
            }
        }
    });
    // a read never holds the key thread either
    let (ends_tx, ends_rx) = mpsc::channel();
    let mut taps = Taps::default();
    let mut dirty = true;
    let step = loop {
        let area = pick::screen(&term);
        if let Some(s) = rx.try_iter().last() {
            v.refresh(s, sessions::now(), area);
            dirty = true;
        }
        if let Ok((n, e)) = ends_rx.try_recv() {
            dirty = true;
            match v.looked(n, e) {
                Step::Continue => {}
                s => break s,
            }
        }
        // after what came, so a tap is on the rows that are there
        if dirty && taps.draw(&mut term, |f| draw(f, f.area(), &mut v, &th)).is_err() {
            break Step::Cancel;
        }
        dirty = false;
        // a kill waits on its read, so look for it sooner
        let wait = if v.reading() { 20 } else { 200 };
        let came = match taps.next(Some(Duration::from_millis(wait))) {
            Ok(None) => continue,
            Ok(Some(came)) => came,
            Err(_) => break Step::Cancel,
        };
        dirty = true;
        let s = match came {
            Input::Key(k) => v.key(k, taps.tapped(), area),
            Input::Row(i) => v.tap(i),
            Input::Mouse(m) => {
                v.mouse(m, area);
                Step::Continue
            }
            Input::Answer(i) => v.answered(i, area),
            Input::Nothing | Input::Paste(_) => Step::Continue,
        };
        match s {
            Step::Continue => {}
            Step::Look(n, id) => {
                let tx = ends_tx.clone();
                std::thread::spawn(move || {
                    let _ = tx.send((n, sessions::ends(&id)));
                });
            }
            s => break s,
        }
    };
    drop(stop);
    drop(term);
    crate::backend::restore(crate::backend::Screen::Tty, false);
    match step {
        Step::Act(act) => match emit(&act, file.as_deref()) {
            Ok(()) => 0,
            Err(e) => {
                crate::out::err_line(format_args!("cockpit-tui: sessions: cannot write the action: {e}"));
                3
            }
        },
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    /// The kill's question stands in the list's place: only its own yes kills, and a window too small to show it
    /// calls it off (#2977).
    #[test]
    fn only_the_yes_of_a_kill_question_kills() {
        let th = Theme::load();
        let key = |c| KeyEvent::from(c);
        let ch = |c| key(KeyCode::Char(c));
        let ends = || Ends {
            windows: 1,
            ..Ends::default()
        };
        // ^X on s1, the question read and drawn, then `ks`: whether they ask for the kill, and its row is lit
        let run = |sizes: &[(u16, u16)], ks: &[KeyEvent]| {
            let one = |i| Sess {
                id: format!("${i}"),
                name: format!("s{i}"),
                num: None,
                attached: 1,
                last: 0,
                wins: vec![],
                panes: vec![],
            };
            let a = Args {
                needs: false,
                current: None,
            };
            let mut v = View::new((1..4).map(one).collect(), &a, true, 0, th.g);
            let big = Rect::new(0, 0, 100, 25);
            let x = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL);
            assert!(matches!(v.key(x, false, big), Step::Look(..)));
            assert!(v.key(ch('y'), false, big) == Step::Continue && v.reading());
            v.looked(1, ends());
            for (w, h) in sizes {
                let mut t = Terminal::new(TestBackend::new(*w, *h)).unwrap();
                t.draw(|f| _ = draw(f, f.area(), &mut v, &th)).unwrap();
            }
            let steps: Vec<Step> = ks.iter().map(|k| v.key(*k, false, big)).collect();
            assert_eq!(v.pick.query, "");
            let last = steps.last().unwrap();
            assert!(steps.iter().all(|s| matches!(s, Step::Continue | Step::Look(..))), "{steps:?}");
            // the agents changed since: asked again, with the no lit
            let mut other = ends();
            other.agents = 1;
            if matches!(last, Step::Look(..)) {
                assert!(v.looked(2, other) == Step::Continue && v.rows(big) == Some(false));
            }
            matches!(last, Step::Look(..))
        };
        let (big, small) = ((100, 25), (20, 6));
        let down = key(KeyCode::Down);
        let enter = key(KeyCode::Enter);
        let x = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL);
        assert_eq!(
            [
                run(&[big], &[ch('y')]),
                run(&[big], &[down, enter]),
                run(&[big], &[enter]),
                run(&[big], &[x]),
                run(&[big], &[ch('2')]),
                run(&[big], &[ch('a')]),
                run(&[small, big], &[x]),
            ],
            [true, true, false, false, false, false, true]
        );
    }
}
