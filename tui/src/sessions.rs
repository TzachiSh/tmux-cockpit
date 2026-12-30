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
use crate::data::{State, fmt_dur, plural};
use crate::panel::view::wrap;
use crate::pick::{self, Look, Pick};
use crate::theme::{Glyphs, Theme};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::mpsc;
use std::time::Duration;
use unicode_width::UnicodeWidthStr;

/// What the search line asks for while a session is renamed.
const NEW_NAME: &str = "New name";

const USAGE: &str = "cockpit-tui sessions [--needs] [--current $N]";
const REFRESH: Duration = Duration::from_secs(2);
/// Columns before the name: digit, state glyph and their spaces.
const LEAD: usize = 4;
/// Before a waiting session's age in the widest rows (#225).
const WAITING: &str = "waiting ";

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
    /// takes an armed kill or a rename with it.
    pub fn refresh(&mut self, fresh: Vec<Sess>, now: u64, area: Rect) {
        let ids: Vec<String> = self.sess.iter().map(|s| s.id.clone()).collect();
        self.sess = sessions::freeze(&ids, fresh, self.needs && self.only);
        self.now = now;
        self.pick.set_rows(rows(&self.sess), area);
        let gone = match &self.mode {
            Mode::Armed { id, .. } | Mode::Rename { id, .. } => !self.sess.iter().any(|s| s.id == *id),
            Mode::Normal => false,
        };
        if gone {
            self.leave();
            self.note = Some(format!("{} that session is gone", self.g.error));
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
        };
        Step::Look(self.look, id)
    }

    /// The answer to read number `n`: the question, or the kill when the yes came and the
    /// same agents and windows end with the session, and as many windows stay, as the question said.
    /// When neither read got a list, the question said that cockpit cannot tell, and the yes is to that.
    /// One for a kill called off is dropped.
    pub fn looked(&mut self, n: u64, new: Ends) -> Step {
        let Mode::Armed {
            id, raw, ends, sure, lit, ..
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
        (*ends, *sure, *lit) = (Some(new), false, false);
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
        Step::Continue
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
                // the digit shown is the frozen position, and the list is whole while the search is empty
                return match self.sess.get(c as usize - '1' as usize) {
                    Some(s) => Self::switch(s),
                    None => Step::Continue,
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

    fn glyph_counts(&self) -> String {
        let mut out = String::new();
        for (s, glyph) in [
            (State::NeedsInput, self.g.needs),
            (State::Error, self.g.error),
            (State::Running, self.g.running),
        ] {
            let n = self.sess.iter().filter(|x| x.state() == Some(s)).count();
            if n > 0 {
                out.push_str(&format!(" {glyph}{n}"));
            }
        }
        out
    }

    /// The line under the search: a note, else the tally.
    pub fn header(&self) -> String {
        if let Some(n) = &self.note {
            return n.clone();
        }
        let n = plural(self.sess.len(), "session");
        let dot = self.g.dot;
        let tally = self.glyph_counts();
        match (self.needs, self.only) {
            (true, true) => format!("needs you {dot}{tally}"),
            (true, false) => format!(
                "nothing needs you {dot} {n}{}",
                if tally.is_empty() {
                    String::new()
                } else {
                    format!(" {dot}{tally}")
                }
            ),
            _ if tally.is_empty() => n,
            _ => format!("{n} {dot}{tally}"),
        }
    }

    /// What an armed kill asks or waits for, and the row of its yes.
    fn question(&self) -> Option<(String, String)> {
        let Mode::Armed { id, name, ends, sure, .. } = &self.mode else {
            return None;
        };
        let say = match ends.as_ref().filter(|_| !sure) {
            None => format!("Checking what runs in {name} ..."),
            Some(ends) => {
                let s = self.sess.iter().find(|s| s.id == *id);
                format!("Kill {name}? {}", s.map(|s| self.doomed(s, ends)).unwrap_or_default())
            }
        };
        Some((say, format!("Kill {name}")))
    }

    /// Whether the yes is lit, where `area` shows the rows to answer. `None` while the question is read, and
    /// where all of it has no room: nothing says yes then.
    fn rows(&self, area: Rect) -> Option<bool> {
        let (Mode::Armed { lit, .. }, Some((say, _))) = (&self.mode, self.question()) else {
            return None;
        };
        let there = !self.reading() && chrome::choice_fits(&self.g, &say, "", 2, self.pick.frame(area).body);
        there.then_some(*lit)
    }

    /// Whether an armed kill waits on a read.
    fn reading(&self) -> bool {
        matches!(self.mode, Mode::Armed { ends: None, .. } | Mode::Armed { sure: true, .. })
    }

    /// What a kill takes with it, the most surprising first.
    fn doomed(&self, s: &Sess, e: &Ends) -> String {
        let mut v = vec![];
        if s.attached > 0 {
            v.push("attached elsewhere".to_string());
        }
        if e.unlisted() {
            v.push(crate::board::CANNOT_TELL.to_string());
        } else {
            v.push(agent_words(s.waiting_ends(), e));
            if e.windows > 0 {
                v.push(plural(e.windows, "window"));
            }
            v.extend(kept_words(e));
        }
        v.join(&format!(" {} ", self.g.dot))
    }

    /// The windows with their state, and the question a waiting one asks.
    pub fn preview(&self, th: &Theme, width: usize) -> String {
        let Some(s) = self.selected() else { return String::new() };
        let mut out = vec![format!("{} {} {}", pick::clean(&s.name), th.g.dot, plural(s.wins.len(), "window"))];
        for w in &s.wins {
            let (glyph, word) = if w.agents == 0 {
                (" ", "no agent".to_string())
            } else {
                let word = match w.state {
                    State::NeedsInput => "needs you",
                    State::Error => "error",
                    State::Running => "running",
                    State::Done => "done",
                    State::Unknown => "idle",
                };
                (th.glyph(w.state).0, word.to_string())
            };
            let here = if w.active { th.g.active } else { " " };
            out.push(format!("{here}{} {glyph} {} {}", w.idx, pick::clean(&w.name), word));
            for l in wrap(&pick::clean(&w.ask), width.saturating_sub(6).max(8)).into_iter().take(3) {
                out.push(format!("      {l}"));
            }
        }
        out.join("\n")
    }

    /// The footer's hints for the mode.
    fn hints(&self, area: Rect) -> Vec<(String, String)> {
        let h = |k: &str, v: &str| (k.to_string(), v.to_string());
        let e = "Enter";
        match &self.mode {
            Mode::Armed { .. } => board::confirm_hints(&self.g, "kill", self.rows(area).map(usize::from)),
            Mode::Rename { .. } => vec![h(e, "rename"), h("esc", "back")],
            Mode::Normal if self.pick.shown.is_empty() && !self.pick.query.is_empty() => {
                vec![h(e, "create"), h("F1", "keys"), h("esc", "close")]
            }
            Mode::Normal => {
                let mut v = vec![h(e, "switch")];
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
            r("any key", "adds to the search, j k q ? included"),
            r(&format!("{}  ^U", g.key_bksp), "delete a letter / clear the search"),
            r("", "move"),
            r(&format!("{}  ^N ^P", g.key_updown), "one row"),
            r("1-9", "switch to that row while the search is empty"),
            r("click", "select a row; click it again to switch"),
            r("", "act"),
            r("Enter", "switch to the row; with no match, create the typed name"),
            r("alt-Enter", "create the typed name even when a row matches"),
            r("^X", "kill the row; it asks first"),
            r("F2", "rename the row; Enter confirms, esc goes back"),
            r("", "leave"),
            r("esc  ^C", "close, print nothing"),
            r("F1", "this help"),
        ]
    }

    fn line(&self, i: usize, sel: bool, w: usize, th: &Theme) -> Line<'static> {
        let s = &self.sess[i];
        let here = self.mine(s);
        let (value, meta) = (Style::new().fg(th.value), Style::new().fg(th.meta));
        let (glyph, gc) = match s.state() {
            Some(st) => th.glyph(st),
            None => (" ", th.meta),
        };
        let digit = if i < 9 { (i + 1).to_string() } else { " ".into() };
        let others = s.attached.saturating_sub(usize::from(here));
        let att = if others > 0 { if th.g.ascii { "@" } else { "◉" } } else { " " };
        // #225: a waiting session's age is how long it has waited, not since it was used
        let wait = s.wait(self.now);
        let age = if here {
            String::new()
        } else {
            fmt_dur(wait.unwrap_or_else(|| s.age(self.now)))
        };
        let (na, nw) = (s.agents(), s.wins.len());
        // wide first; the name needs 16 cells to afford the long counts, 10 the short.
        // The "waiting " label takes 8 more on top of the wide tier, and widens every row's
        // age slot to keep the columns: a popup too narrow for it keeps the wide tier
        // without the label, so the label goes before the counts and the name shrink.
        // Your own session prints no age, so its wait asks for no label.
        let wide = LEAD + 16 + 25;
        let label = w >= wide + WAITING.len() && self.sess.iter().any(|x| x.since().is_some() && !self.mine(x));
        let slot = if label { WAITING.len() + 5 } else { 5 };
        let right = if w >= wide {
            let ag = if na == 0 { th.g.dash.to_string() } else { plural(na, "agent") };
            let age = if label && wait.is_some() && !here {
                format!("{WAITING}{age}")
            } else {
                age
            };
            format!("{ag:<9} {:<6} {att} {age:>slot$}", plural(nw, "win"))
        } else if w >= LEAD + 10 + 16 {
            let ag = if na == 0 { "-".to_string() } else { format!("{na}a") };
            format!("{:<7} {att} {age:>5}", format!("{ag} {nw}w"))
        } else {
            format!("{att} {age:>5}")
        };
        let room = w.saturating_sub(LEAD + right.width() + 1);
        let tag = if here { " (here)" } else { "" };
        let name = th.g.trunc_middle(&pick::clean(&s.name), room.saturating_sub(tag.len()).max(1));
        let used = LEAD + name.width() + tag.len();
        let pad = w.saturating_sub(used + right.width());
        let name_style = if sel { value.add_modifier(Modifier::BOLD) } else { value };
        Line::from(vec![
            Span::styled(format!("{digit} "), meta),
            Span::styled(glyph, Style::new().fg(gc)),
            Span::raw(" "),
            Span::styled(name, name_style),
            Span::styled(tag, meta),
            Span::raw(" ".repeat(pad)),
            Span::styled(right, meta),
        ])
    }
}

/// The windows a kill of a session leaves open, as another session has them too (#3050).
pub fn kept_words(e: &Ends) -> Option<String> {
    let stay = if e.kept == 1 { "stays" } else { "stay" };
    (e.kept > 0).then(|| format!("{} {stay} open in another session", plural(e.kept, "window")))
}

/// The agents that end with a session, `waiting` of them waiting on you.
pub fn agent_words(waiting: usize, e: &Ends) -> String {
    let mut agents = match (e.agents, waiting) {
        (0, _) if e.unsure => "no agents seen".to_string(),
        (0, _) if e.kept > 0 => "no agent ends".to_string(),
        (0, _) => "no agents".to_string(),
        (n, 0) => plural(n, "agent"),
        (n, w) => format!("{} ({w} waiting)", plural(n, "agent")),
    };
    for (n, how) in [(e.stopped, "stopped"), (e.background, "in the background")] {
        if n > 0 {
            agents.push_str(&format!(", {n} {how}"));
        }
    }
    if e.unsure {
        agents.push_str(", maybe others, cockpit cannot tell");
    }
    agents
}

/// Syncs what depends on the selection and the mode, then draws. Under the floor the card hides
/// what an armed kill asks, so the kill is called off there, whatever comes next (#2977).
pub fn draw(f: &mut Frame, area: Rect, v: &mut View, th: &Theme) -> chrome::Drawn {
    if pick::too_small(area) && matches!(v.mode, Mode::Armed { .. }) {
        v.mode = Mode::Normal;
    }
    v.pick.help_len = v.help().len();
    if let Some((say, yes)) = v.question().filter(|_| v.pick.help.is_none()) {
        let shell = Shell {
            title: v.pick.titled(),
            hints: v.hints(area),
            count: String::new(),
        };
        let mut drawn = shell.draw(f, area, th);
        let yes = chrome::Answer {
            text: &yes,
            ..Default::default()
        };
        let lit = v.rows(area).map(usize::from);
        let ask = chrome::Choice {
            say: &say,
            lost: "",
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
    v.pick.preview = Some(v.preview(th, pw));
    let row = |i: usize, sel: bool, w: usize| v.line(i, sel, w, th);
    let look = Look {
        hints: Some(v.hints(area)),
        help: Some(v.help()),
        row: Some(&row),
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
            Input::Nothing => Step::Continue,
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
