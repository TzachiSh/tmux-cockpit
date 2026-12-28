//! `cockpit-tui settings screen` (#3130): every setting in a list to search, with its value, its default
//! and where the value comes from. A button row changes the chosen one, resets it, or resets all (#3133).
use super::saved::{self, Undo};
use super::{Change, Entry, Fix, Found, Setting};
use crate::buttons::{self, Button, TAP_GUARD_MS, Wait};
use crate::panel::app::{edit, pasted, put};
use crate::panel::view::{cursor_style, many, typed};
use crate::pick::{self, Look, Opts, Outcome, Pick, Row};
use crate::theme::Theme;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

/// Narrower than this a row has the name and the value alone, and the lines below the list say the rest.
const WIDE: usize = 60;
/// The list keeps this many rows, whatever the lines below it need.
const LIST_MIN: usize = 3;
/// From this height on there is a blank line above the columns and one above the lines below the list.
const TALL: u16 = 30;
/// The lines below the list for most settings, so the list moves only for a long value.
const BELOW: usize = 5;

/// What a button does.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Act {
    Change,
    /// Shows a row that nothing changes, whole.
    Whole,
    Reset,
    ResetAll,
    /// Closes the screen.
    Close,
    /// Saves the word that is chosen, or the text of the box.
    Save,
    /// Saves the command that was shown.
    Sure,
    /// Opens the diagnostic, or reads every value again for it.
    Check,
    /// Puts the chosen problem right.
    Fix,
    Next,
    /// Resets each value that the list named.
    AllOfThem,
    Back,
}

/// What is open.
enum View {
    List,
    /// A row's text alone.
    Whole,
    /// The value of tmux.conf that the saved one hides, beside it.
    Both,
    /// The words of a setting, and the chosen one.
    Words(usize),
    /// A box, and its cursor.
    Box(String, usize),
    /// A command, before it is saved.
    Command(String),
    /// What a reset of all changes.
    All(Vec<Undo>),
    /// The problems, and the chosen one.
    Check(usize),
}

/// A change that the loop makes once the screen says so.
enum Do {
    Set(&'static str, String),
    /// A misspelt option, the setting it means and its value.
    Meant(String, &'static str, String),
    Reset(Vec<String>),
}

/// The most rows of the buttons and their line.
const FEET: usize = 4;

struct Screen {
    pick: Pick,
    all: Vec<Entry>,
    wrong: Vec<Found>,
    /// Places to tap in place of keys.
    tablet: bool,
    view: View,
    lit: usize,
    /// The first line of a text that is longer than its room.
    top: usize,
    /// Whether the last line of the command was on screen: before that it cannot be saved.
    read: bool,
    /// What the last change did, or why it did not, until the next key.
    said: Option<Result<String, String>>,
    todo: Option<Do>,
    /// How many changes were tried, so that each one is a new screen for [`Wait`].
    tries: usize,
    wait: Wait<Seen>,
}

/// What a second Enter or tap must not answer unread: the view, the changes tried and the help.
type Seen = (std::mem::Discriminant<View>, usize, bool);

/// A variable that is set is no change of a setting, and its source says that it is set.
fn changed(e: &Entry) -> bool {
    e.changed && !e.option.is_empty()
}

/// The title's row is over the list's area.
fn under_title(area: Rect) -> Rect {
    let title = area.height.min(1);
    Rect {
        y: area.y + title,
        height: area.height - title,
        ..area
    }
}

/// The rows between the list and the lines below it: "more below", and a blank one with room for it.
fn gaps(area: Rect) -> usize {
    1 + usize::from(area.height >= TALL)
}

/// `text` in `w` columns, cut or filled up.
fn cell(th: &Theme, text: &str, w: usize) -> String {
    let text = th.g.trunc(text, w);
    let gap = w.saturating_sub(text.width());
    text + &" ".repeat(gap)
}

/// The widths of the name, the value, the default and the source in a row of `w`. A narrow row has no last two.
fn columns(w: usize) -> [usize; 4] {
    let w = w.saturating_sub(3);
    if w + 3 < WIDE {
        let name = w * 3 / 5;
        return [name, w - name, 0, 0];
    }
    let from = 12;
    let name = (w * 2 / 5).min(32);
    let default = (w - from - name) * 2 / 5;
    [name, w - from - name - default, default, from]
}

/// The list's rows, each group under its heading.
fn rows(all: &[Entry]) -> Vec<Row> {
    let mut rows = vec![];
    let mut group = "";
    for (i, e) in all.iter().enumerate() {
        if e.group.0 != group {
            group = e.group.0;
            rows.push(Row {
                key: vec![],
                text: group.into(),
            });
        }
        rows.push(Row {
            key: i.to_string().into_bytes(),
            text: format!("{} {} {group} {}", e.name, e.option, e.about),
        });
    }
    rows
}

fn button(act: Act, name: &'static str, line: String) -> Button<Act> {
    Button {
        act,
        name,
        line,
        paid: false,
    }
}

impl Screen {
    fn new(all: Vec<Entry>, wrong: Vec<Found>, tablet: bool) -> Self {
        let opts = Opts {
            prompt: "Find".into(),
            header: String::new(),
            preview: None,
            copy: false,
        };
        let mut pick = Pick::new(rows(&all), &opts, None);
        pick.mark = ":";
        Self {
            pick,
            all,
            wrong,
            tablet,
            view: View::List,
            lit: 0,
            top: 0,
            read: false,
            said: None,
            todo: None,
            tries: 0,
            wait: Wait::default(),
        }
    }

    fn shown(&self) -> Seen {
        (std::mem::discriminant(&self.view), self.tries, self.pick.help.is_some())
    }

    /// The row that is chosen.
    fn chosen(&self) -> Option<&Entry> {
        self.pick.shown.get(self.pick.sel).and_then(|&i| self.entry(&self.pick.rows[i]))
    }

    fn open(&mut self, view: View, lit: usize) {
        (self.view, self.lit, self.top, self.read) = (view, lit, 0, false);
    }

    /// When a change of `s` made here counts. The screen runs the load itself.
    fn counts(&self, s: &Setting) -> String {
        let poll = self
            .all
            .iter()
            .find(|e| e.option == saved::POLL)
            .and_then(|e| e.raw.as_deref())
            .unwrap_or("");
        saved::counts(s, Some("at once"), poll)
    }

    fn buttons(&self) -> Vec<Button<Act>> {
        let e = self.chosen();
        let s = e.and_then(|e| e.setting);
        let when = s.map(|s| self.counts(s)).unwrap_or_default();
        let back = || button(Act::Back, "Cancel", "Nothing changes.".into());
        let mut all = vec![];
        match (&self.view, e, s) {
            (View::List, Some(e), s) => {
                match s {
                    Some(s) if s.change != Change::Never => {
                        let how = if s.allowed.words().is_empty() {
                            "Opens a box to type the value in."
                        } else {
                            "Shows the values to pick from."
                        };
                        all.push(button(Act::Change, "Change", how.into()));
                        all.extend(self.reset(e));
                    }
                    _ => all.push(button(
                        Act::Whole,
                        "Show whole",
                        "Shows all of its text. Nothing here changes it.".into(),
                    )),
                }
                all.push(button(Act::Check, "Check all", "Lists what is wrong, and changes nothing.".into()));
                self.reset_all(&mut all);
            }
            (View::Check(at), ..) => {
                let f = self.wrong.get(*at);
                if let Some(f) = f
                    && let Some((name, line)) = fix(f)
                {
                    all.push(button(Act::Fix, name, line));
                }
                if f.is_some_and(|f| self.row_of(f).is_some()) {
                    all.push(button(Act::Change, "Change", "Another value for this one.".into()));
                }
                if self.wrong.len() > 1 {
                    all.push(button(Act::Next, "Next problem", String::new()));
                }
                all.push(button(Act::Check, "Check again", "Reads every value again.".into()));
                all.push(button(Act::Back, "Back", String::new()));
            }
            (View::List, None, _) => self.reset_all(&mut all),
            (View::Whole, ..) => all.push(button(Act::Back, "Back", String::new())),
            (View::Both, Some(e), _) => {
                all.push(button(Act::Back, "Keep", "Nothing changes.".into()));
                all.extend(self.reset(e).map(|b| Button {
                    name: "Use the one from tmux.conf",
                    ..b
                }));
                all.push(button(Act::Change, "Change", "Another value, saved here.".into()));
            }
            (View::Words(at), _, Some(s)) => {
                let word = s.allowed.words().get(*at).map_or("", |(w, _)| w);
                all.push(button(Act::Save, "Use it", format!("Saves {word}. It counts {when}.")));
                all.push(back());
            }
            (View::Box(..), _, Some(s)) if s.change == Change::AfterShowing => {
                all.push(button(Act::Save, "Go on", "Shows the whole command before it is saved.".into()));
                all.push(back());
            }
            (View::Box(..), ..) => {
                all.push(button(Act::Save, "Save", format!("Saves it. It counts {when}.")));
                all.push(back());
            }
            (View::Command(_), ..) if !self.read => {
                all.push(button(Act::Back, "Cancel", "Read to its end first: PgDn shows more.".into()));
            }
            (View::Command(_), ..) => {
                all.push(button(
                    Act::Sure,
                    "Save this command",
                    format!("Cockpit runs it as it is. It counts {when}."),
                ));
                all.push(back());
            }
            (View::All(list), ..) => {
                let n = list.len();
                let s = if n == 1 { "" } else { "s" };
                all.push(button(Act::AllOfThem, "Reset them", format!("Changes {n} setting{s} at once.")));
                all.push(back());
            }
            _ => all.push(back()),
        }
        if self.tablet && matches!(self.view, View::List) {
            all.push(button(Act::Close, "Close", String::new()));
        }
        all
    }

    fn reset(&self, e: &Entry) -> Option<Button<Act>> {
        let line = match &e.back {
            Some((then, "default")) => format!("Back to {then}, the default."),
            Some((then, from)) => format!("Back to {then}, from {from}."),
            None if e.changed => format!("Saves {}, the default. tmux.conf still says {}.", e.default, e.now),
            None => return None,
        };
        Some(button(Act::Reset, "Reset", line))
    }

    fn reset_all(&self, to: &mut Vec<Button<Act>>) {
        if self.all.iter().any(|e| e.back.is_some()) {
            to.push(button(
                Act::ResetAll,
                "Reset all",
                "Lists what would change, and asks first.".into(),
            ));
        }
    }

    /// Whether the screen closes.
    fn act(&mut self, act: Act) -> bool {
        match (act, &self.view) {
            (Act::Check, _) => {
                self.said = self.read().err().map(Err);
                self.open(View::Check(0), 0);
                return false;
            }
            (Act::Next, View::Check(at)) => {
                let next = (at + 1) % self.wrong.len().max(1);
                self.view = View::Check(next);
                // the same button, wherever it is for this problem
                self.lit = self.buttons().iter().position(|b| b.act == Act::Next).unwrap_or(0);
                return false;
            }
            (Act::Fix, View::Check(at)) => {
                match self.wrong.get(*at).map(|f| (f.fix, f.option.clone(), f.now.clone())) {
                    // a command is shown whole before it is saved
                    Some((Fix::Meant(s), _, now)) if s.change == Change::AfterShowing => {
                        self.go_to(s.option);
                        self.open(View::Command(now), 0);
                    }
                    Some((Fix::Meant(s), name, now)) => self.todo = Some(Do::Meant(name, s.option, now)),
                    Some((Fix::Default(s), ..)) => self.todo = Some(Do::Set(s.option, s.default.into())),
                    _ => {}
                }
                return false;
            }
            (Act::Change, View::Check(at)) => {
                if let Some(option) = self.wrong.get(*at).and_then(|f| self.row_of(f)).map(|e| e.option) {
                    self.go_to(option);
                }
            }
            (Act::Back, _) => {
                self.open(View::List, 0);
                return false;
            }
            _ => {}
        }
        let Some(i) = self.pick.shown.get(self.pick.sel).copied() else {
            if act == Act::ResetAll {
                self.list_all();
            }
            return act == Act::Close;
        };
        let e = std::str::from_utf8(&self.pick.rows[i].key)
            .ok()
            .and_then(|k| k.parse::<usize>().ok());
        let Some(e) = e.and_then(|i| self.all.get(i)) else { return false };
        let s = e.setting;
        match (act, s) {
            (Act::Close, _) => return true,
            (Act::Whole, _) => self.open(View::Whole, 0),
            (Act::ResetAll, _) => self.list_all(),
            (Act::Change, Some(s)) => {
                let hidden = e.back.as_ref().is_some_and(|(_, from)| *from != "default");
                let words = s.allowed.words();
                let view = if hidden && matches!(self.view, View::List) {
                    View::Both
                } else if words.is_empty() {
                    let text = e.raw.clone().unwrap_or_default();
                    let end = text.len();
                    View::Box(text, end)
                } else {
                    View::Words(words.iter().position(|(w, _)| Some(*w) == e.raw.as_deref()).unwrap_or(0))
                };
                self.open(view, 0);
            }
            (Act::Reset, Some(s)) => {
                self.todo = Some(match e.back {
                    Some(_) => Do::Reset(vec![s.option.into()]),
                    None => Do::Set(s.option, s.default.into()),
                });
            }
            (Act::Save | Act::Sure, Some(s)) => match &self.view {
                View::Words(at) => {
                    self.todo = s.allowed.words().get(*at).map(|(w, _)| Do::Set(s.option, w.to_string()));
                }
                View::Box(text, _) if s.change == Change::AfterShowing && !text.is_empty() => {
                    let text = text.clone();
                    self.open(View::Command(text), 0);
                }
                View::Box(text, _) | View::Command(text) => self.todo = Some(Do::Set(s.option, text.clone())),
                _ => {}
            },
            (Act::AllOfThem, _) => {
                if let View::All(list) = &self.view {
                    self.todo = Some(Do::Reset(list.iter().map(|u| u.option.clone()).collect()));
                }
            }
            _ => {}
        }
        false
    }

    fn list_all(&mut self) {
        match saved::undo() {
            Ok(list) => self.open(View::All(list), 1),
            Err(why) => self.said = Some(Err(why)),
        }
    }

    /// Makes the change that a button asked for, and reads every value again.
    fn run(&mut self) {
        let done = match self.todo.take() {
            None => return,
            // each button that leads here showed the whole value
            Some(Do::Set(option, v)) => saved::set(option, &v, true).map_err(|no| match no {
                saved::No::ShowFirst(why) | saved::No::Because(why) => why,
            }),
            Some(Do::Meant(name, option, v)) => saved::meant(&name, option, &v).map_err(|no| match no {
                saved::No::ShowFirst(why) | saved::No::Because(why) => why,
            }),
            Some(Do::Reset(options)) => saved::reset(&options),
        };
        self.tries += 1;
        let checks = matches!(self.view, View::Check(_));
        if done.is_ok() {
            self.open(if checks { View::Check(0) } else { View::List }, 0);
        }
        self.said = Some(done.map(|t| t.trim_end().to_string()));
        if let Err(why) = self.read() {
            self.said = Some(Err(why));
        }
    }

    fn read(&mut self) -> Result<(), String> {
        let (all, wrong) = read()?;
        // the next frame's `fit` puts the chosen row in sight
        self.pick.set_rows(rows(&all), Rect::default());
        (self.all, self.wrong) = (all, wrong);
        Ok(())
    }

    /// The row of the setting that `f` names, when a button may change it.
    fn row_of(&self, f: &Found) -> Option<&Entry> {
        self.all
            .iter()
            .find(|e| e.option == f.option && e.setting.is_some_and(|s| s.change != Change::Never))
    }

    /// Chooses the row of `option` in the whole list.
    fn go_to(&mut self, option: &str) {
        self.pick.query.clear();
        self.pick.shown = pick::filter(&self.pick.rows, "");
        let at = |i: &usize| self.entry(&self.pick.rows[*i]).is_some_and(|e| e.option == option);
        self.pick.sel = self.pick.shown.iter().position(at).unwrap_or(0);
    }

    fn entry(&self, row: &Row) -> Option<&Entry> {
        self.all.get(std::str::from_utf8(&row.key).ok()?.parse::<usize>().ok()?)
    }

    fn wrong(&self, e: &Entry) -> Option<&Found> {
        self.wrong.iter().find(|f| !e.option.is_empty() && f.option == e.option)
    }

    /// What the chosen setting is, in lines of `w`.
    fn about(&self, th: &Theme, w: usize) -> Vec<Line<'static>> {
        let Some(e) = self.chosen() else { return vec![] };
        let (value, meta) = (Style::new().fg(th.value), Style::new().fg(th.meta));
        let mut out = many(&format!("{}: {}", e.name, e.about), w, "", value);
        if let Some(f) = self.wrong(e) {
            out.extend(many(&format!("! It {}: {}.", f.wrong, f.right), w, "", Style::new().fg(th.needs)));
        }
        let was = if e.was.is_empty() { String::new() } else { format!(" ({})", e.was) };
        out.extend(many(&format!("Now: {}{was}", e.now), w, "", value));
        if let Some(s) = e.setting {
            let when = match s.change {
                Change::Never => "Only shown: it goes in tmux.conf.".into(),
                _ => format!("A change here counts {}.", self.counts(s)),
            };
            out.extend(many(&format!("Allowed: {}. {when}", s.allowed), w, "", meta));
        }
        if !e.option.is_empty() {
            out.extend(many(&format!("Option: {}", e.option), w, "", meta));
        }
        out
    }

    /// Gives the lines below the list their room, and keeps the selection on the screen.
    fn fit(&mut self, th: &Theme, area: Rect) {
        let list = under_title(area);
        // off a heading, so that the lines measured are those of a setting
        self.pick.clamp(list);
        let w = usize::from(area.width).saturating_sub(2);
        let feet = buttons::draw(th, &self.buttons(), self.lit, w, FEET).0.len();
        if let View::Command(text) = &self.view {
            let n = whole(text, w, Style::new()).len();
            // the room it has with the most rows of buttons, as Save adds one
            let room = usize::from(area.height).saturating_sub(4 + FEET + self.said_lines(th, area).len());
            let seen = if self.top == 0 {
                room
            } else {
                self.top + self.page_room(th, area).1
            };
            if !self.read && room > 0 && seen >= n {
                self.read = true;
                self.top = n.saturating_sub(room);
            }
        }
        let need = self.about(th, w).len().max(BELOW) + gaps(area) + feet.max(2);
        // the search, the columns and the footer have a row each
        let room = usize::from(list.height).saturating_sub(2 + gaps(area) + LIST_MIN);
        self.pick.below = need.min(room) as u16;
        let [name, now, default, from] = columns(usize::from(area.width).saturating_sub(2));
        let mut head = format!("  {}{}", cell(th, "Setting", name), cell(th, "Now", now));
        if from > 0 {
            head += &format!("{}From", cell(th, "Default", default));
        }
        self.pick.header = "\n".repeat(gaps(area) - 1) + &head;
        self.pick.clamp(list);
    }

    fn row(&self, th: &Theme, row: &Row, chosen: bool, w: usize) -> Line<'static> {
        let Some(e) = self.entry(row) else {
            let st = Style::new().fg(th.accent).add_modifier(Modifier::BOLD);
            return Line::styled(format!(" {}", th.g.trunc(&row.text, w)), st);
        };
        let wrong = self.wrong(e).is_some();
        let mark = match (wrong, changed(e), th.g.ascii) {
            (true, ..) => "!",
            (_, true, true) => "*",
            (_, true, false) => "●",
            _ => " ",
        };
        let colour = if wrong { th.needs } else { th.value };
        let mut st = Style::new().fg(colour);
        if chosen {
            st = st.add_modifier(Modifier::BOLD);
        }
        let [name, now, default, from] = columns(w);
        // a column's last cell stays empty, so two long texts don't run together
        let col = |text: &str, w: usize| cell(th, &th.g.trunc(text, w.saturating_sub(1)), w);
        Line::from(vec![
            Span::styled(if chosen { th.g.active } else { " " }, Style::new().fg(th.accent)),
            Span::styled(mark, Style::new().fg(if wrong { th.needs } else { th.accent })),
            Span::styled(format!(" {}{}", col(e.name, name), col(&e.now, now)), st),
            Span::styled(
                format!("{}{}", col(&e.default, default), cell(th, e.from, from)),
                Style::new().fg(if wrong { th.needs } else { th.meta }),
            ),
        ])
    }

    /// The buttons and their line over the footer, and where each is.
    fn feet(&self, th: &Theme, area: Rect) -> (Vec<Line<'static>>, Vec<(Rect, usize)>) {
        let (lines, mut at) = buttons::draw(th, &self.buttons(), self.lit, usize::from(area.width).saturating_sub(2), FEET);
        let y = area.bottom().saturating_sub(1 + lines.len() as u16);
        at.iter_mut().for_each(|(r, _)| (r.x, r.y) = (r.x + area.x + 1, r.y + y));
        (lines, at)
    }

    /// The text of an open view, and under it the lines that have to stay in sight.
    fn page(&self, th: &Theme, w: usize) -> (Vec<Line<'static>>, Vec<Line<'static>>) {
        let (value, meta) = (Style::new().fg(th.value), Style::new().fg(th.meta));
        let bold = Style::new().fg(th.accent).add_modifier(Modifier::BOLD);
        let e = self.chosen();
        let mut info = match &self.view {
            View::All(_) | View::Check(_) => vec![],
            View::Command(text) => whole(text, w, value),
            _ => self.about(th, w),
        };
        let mut main = vec![];
        match &self.view {
            View::Both => {
                if let Some(e) = e
                    && let Some((conf, _)) = &e.back
                {
                    main.extend(many(&format!("Now        {}, from this screen", e.now), w, "", value));
                    let not = "not used while this screen has a value";
                    main.extend(many(&format!("tmux.conf  {conf}, {not}"), w, "", Style::new().fg(th.needs)));
                    main.extend(many(&format!("Default    {}", e.default), w, "", value));
                }
            }
            View::Words(at) => {
                let s = e.and_then(|e| e.setting);
                for (i, (word, means)) in s.map(|s| s.allowed.words()).unwrap_or_default().iter().enumerate() {
                    let now = e.is_some_and(|e| e.raw.as_deref() == Some(*word)).then_some("now");
                    let default = s.is_some_and(|s| s.default == *word).then_some("the default");
                    let notes: Vec<&str> = [*means].into_iter().filter(|m| !m.is_empty()).chain(now).chain(default).collect();
                    let (cur, st) = if i == *at { (th.g.active, bold) } else { (" ", value) };
                    let line = format!("{cur} {word:<9}{}", notes.join(", "));
                    main.push(Line::styled(th.g.trunc(line.trim_end(), w), st));
                }
            }
            View::Box(text, cur) => {
                if e.is_some_and(|e| e.raw.is_none()) {
                    info.extend(many("A part of the value now is hidden, so the box starts empty.", w, "", meta));
                }
                main.extend(typed(&th.g, text, *cur, w, value, cursor_style(th)).0);
            }
            View::All(list) => {
                for u in list {
                    let name = super::ALL
                        .iter()
                        .find(|s| s.option == u.option)
                        .map_or(u.option.as_str(), |s| s.name);
                    let from = if u.from == "default" { "the default" } else { "from tmux.conf" };
                    let line = format!("{}: {} goes back to {}, {from}", pick::clean(name), u.saved, u.then);
                    info.extend(many(&line, w, "", value));
                }
            }
            View::Check(at) => {
                for (i, f) in self.wrong.iter().enumerate() {
                    let (cur, st) = if i == *at { (th.g.active, bold) } else { (" ", value) };
                    let line = format!("{cur} ! {}: {}", name_of(&f.option), super::safe(&f.now));
                    info.push(Line::styled(th.g.trunc(&line, w), st));
                }
                if let Some(f) = self.wrong.get(*at) {
                    main.extend(many(
                        &format!("{} {}.", pick::clean(&f.option), f.wrong),
                        w,
                        "",
                        Style::new().fg(th.needs),
                    ));
                    main.extend(many(&format!("What is right: {}.", f.right), w, "", value));
                } else {
                    main.push(Line::styled("Every value is one that cockpit takes.", value));
                }
            }
            View::List | View::Whole | View::Command(_) => {}
        }
        (info, main)
    }

    /// How many of the page's text lines there are, and the rows they have.
    fn page_room(&self, th: &Theme, area: Rect) -> (usize, usize) {
        let (info, main) = self.page(th, usize::from(area.width).saturating_sub(2));
        // the title, a blank line under it, one over the buttons and the footer
        let taken = 4 + self.feet(th, area).0.len() + main.len() + usize::from(!main.is_empty()) + self.said_lines(th, area).len();
        (info.len(), usize::from(area.height).saturating_sub(taken))
    }

    fn said_lines(&self, th: &Theme, area: Rect) -> Vec<Line<'static>> {
        let w = usize::from(area.width).saturating_sub(2);
        match &self.said {
            None => vec![],
            Some(Ok(t)) => many(t, w, "", Style::new().fg(th.done)),
            Some(Err(t)) => many(t, w, "", Style::new().fg(th.needs)),
        }
    }

    fn render(&self, f: &mut Frame, th: &Theme) {
        let area = f.area();
        let list = under_title(area);
        let owned = |ps: &[(&str, &str)]| ps.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>();
        let leave = if matches!(self.view, View::List) { "closes" } else { "goes back" };
        let mut hints = vec![(th.g.key_tab, "moves on"), (th.g.key_enter, "does what is lit"), ("esc", leave)];
        if matches!(self.view, View::List) {
            hints.extend([("type", "search"), ("F1", "keys")]);
        }
        let help = [
            ("any key", "adds to the search"),
            ("⌫  ^U", "delete a letter / clear the search"),
            (th.g.key_updown, "one row"),
            ("PgUp PgDn", "a page"),
            ("Home End", "first / last"),
            ("tab", "the next button"),
            ("enter", "does what the lit button says"),
            ("click, wheel", "choose a row / scroll"),
            ("esc", "back, or close"),
        ];
        let hints = owned(if self.tablet { &[] } else { &hints });
        let row = |r: &Row, chosen: bool, w: usize| self.row(th, r, chosen, w);
        let look = Look {
            title: Some("settings"),
            hints: Some(hints.clone()),
            help: Some(owned(&help)),
            row: Some(&row),
            ..Look::default()
        };
        // the card for a small window and the help take the whole area
        if pick::too_small(list) || self.pick.help.is_some() {
            pick::render_with(f, if pick::too_small(list) { area } else { list }, &self.pick, th, &look);
            return;
        }
        let w = usize::from(area.width).saturating_sub(2);
        let pad = |r: Rect| Rect {
            x: r.x + 1,
            width: r.width.saturating_sub(2),
            ..r
        };
        let bold = Style::new().fg(th.accent).add_modifier(Modifier::BOLD);
        let (feet, _) = self.feet(th, area);
        let over = feet.len() + 1;
        let feet_at = Rect {
            y: area.bottom().saturating_sub(over as u16),
            height: feet.len() as u16,
            ..area
        };
        let said = self.said_lines(th, area);
        let title = match self.view {
            View::List => self.title(),
            View::All(_) => "Reset all: what would change".into(),
            View::Check(_) => {
                let n = self.wrong.len();
                let fine = super::ALL
                    .iter()
                    .filter(|s| !self.wrong.iter().any(|f| f.option == s.option))
                    .count();
                format!("Check: {n} problem{}, {fine} settings are fine", if n == 1 { "" } else { "s" })
            }
            _ => self.chosen().map_or("", |e| e.name).into(),
        };
        f.render_widget(Line::styled(th.g.trunc(&format!(" {title}"), w), bold), Rect { height: 1, ..area });
        if matches!(self.view, View::List) {
            pick::render_with(f, list, &self.pick, th, &look);
            let g = pick::geo(list, &self.pick);
            let more = self.pick.top + usize::from(g.list.height) < self.pick.shown.len();
            let mut lines = vec![Line::styled(if more { "more below" } else { "" }, Style::new().fg(th.meta)).right_aligned()];
            lines.resize(gaps(area), Line::default());
            // what a change did stands in for the text, as both may not fit
            let text = if said.is_empty() { self.about(th, w) } else { said };
            let room = usize::from(g.below.height).saturating_sub(gaps(area) + feet.len());
            lines.extend(cut(th, text, 0, room));
            f.render_widget(Paragraph::new(lines), pad(g.below));
        } else {
            let (info, mut main) = self.page(th, w);
            let (_, room) = self.page_room(th, area);
            if let View::Box(text, cur) = &self.view {
                // a text longer than its room is shown up to the cursor's line
                let at = typed(&th.g, text, *cur, w, Style::new(), Style::new()).1;
                let most = usize::from(area.height).saturating_sub(4 + feet.len() + said.len()).max(1);
                let first = (at + 1).saturating_sub(most);
                main = main.into_iter().skip(first).take(most).collect();
            }
            let mut lines = vec![Line::default()];
            let top = match self.view {
                // the chosen one stays in sight over the line that says how many are left
                View::Check(at) if info.len() > room => (at + 2).saturating_sub(room),
                _ => self.top,
            };
            lines.extend(cut(th, info, top, room));
            if !main.is_empty() {
                lines.push(Line::default());
                lines.extend(main);
            }
            lines.extend(said);
            let body = Rect {
                y: area.y + 1,
                height: area.height.saturating_sub(1 + over as u16),
                ..area
            };
            f.render_widget(Paragraph::new(lines), pad(body));
            let foot = Rect {
                y: area.bottom() - 1,
                height: 1,
                ..area
            };
            f.render_widget(crate::chrome::footer(th, hints, usize::from(area.width), 3), foot);
        }
        f.render_widget(Paragraph::new(feet), pad(feet_at));
    }

    fn title(&self) -> String {
        let mut title = format!("Settings: {} changed", self.all.iter().filter(|e| changed(e)).count());
        match self.wrong.len() {
            0 => {}
            1 => title += ", 1 problem",
            n => title += &format!(", {n} problems"),
        }
        title
    }

    /// Whether the key closes the screen.
    fn key(&mut self, th: &Theme, k: KeyEvent, area: Rect) -> bool {
        let list = under_title(area);
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && k.code == KeyCode::Char('c') {
            return true;
        }
        if pick::too_small(list) || self.pick.help.is_some() {
            return self.pick.key(k, list) == Outcome::Cancel;
        }
        self.said = None;
        let buttons = self.buttons();
        if let Some(lit) = buttons::moved(k.code, self.lit, buttons.len().max(1)) {
            self.lit = lit;
            return false;
        }
        if k.code == KeyCode::Enter {
            return buttons.get(self.lit).is_some_and(|b| self.act(b.act));
        }
        if matches!(self.view, View::List) {
            let before = self.pick.shown.get(self.pick.sel).copied();
            let closes = self.pick.key(k, list) == Outcome::Cancel;
            // the lit button was meant for the row before
            if self.pick.shown.get(self.pick.sel).copied() != before {
                self.lit = 0;
            }
            return closes;
        }
        if k.code == KeyCode::Esc {
            self.open(View::List, 0);
            return false;
        }
        let (n, room) = self.page_room(th, area);
        let words = self.chosen().and_then(|e| e.setting).map_or(0, |s| s.allowed.words().len());
        match (&mut self.view, k.code) {
            (View::Check(at), KeyCode::Up) => (*at, self.lit) = (at.saturating_sub(1), 0),
            (View::Check(at), KeyCode::Down) => (*at, self.lit) = ((*at + 1).min(self.wrong.len().saturating_sub(1)), 0),
            (View::Words(at), KeyCode::Up) => *at = at.saturating_sub(1),
            (View::Words(at), KeyCode::Down) => *at = (*at + 1).min(words.saturating_sub(1)),
            (View::Box(text, cur), c) if !matches!(c, KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown) => {
                edit(text, cur, k, ctrl, false);
            }
            (_, c) => {
                if let Some(top) = crate::chrome::scroll(c, self.top, n.saturating_sub(room.saturating_sub(1)), room) {
                    self.top = if n > room { top } else { 0 };
                }
            }
        }
        false
    }

    /// Whether the tap closes the screen.
    fn mouse(&mut self, th: &Theme, m: MouseEvent, area: Rect, now: u64) -> bool {
        let list = under_title(area);
        let tap = matches!(m.kind, MouseEventKind::Down(MouseButton::Left));
        // no key has to be there in tablet mode: the help and the small card close with a tap too
        if pick::too_small(list) {
            return tap && self.tablet;
        }
        if self.pick.help.is_some() {
            if tap {
                self.pick.help = None;
            }
            return false;
        }
        if tap {
            if !self.wait.takes_tap() {
                return false;
            }
            self.said = None;
            let hit = |r: &Rect| r.contains((m.column, m.row).into());
            if let Some(i) = self.feet(th, area).1.iter().find(|(r, _)| hit(r)).map(|(_, i)| *i) {
                let was = std::mem::replace(&mut self.lit, i);
                if was != i && self.buttons().get(i).is_some_and(|b| b.act == Act::AllOfThem) {
                    // what it does is read first
                    self.wait.guard_taps(now);
                    return false;
                }
                return self.buttons().get(i).is_some_and(|b| self.act(b.act));
            }
        }
        if matches!(self.view, View::List) {
            let before = self.pick.sel;
            self.pick.mouse(m, list);
            if self.pick.sel != before {
                self.lit = 0;
            }
        } else if tap {
            // the words are the page's last lines over the buttons
            let (_, main) = self.page(th, usize::from(area.width).saturating_sub(2));
            let (n, room) = self.page_room(th, area);
            let first = area.y + 2 + n.min(room) as u16 + 1;
            if let View::Words(at) = &mut self.view
                && (first..first + main.len() as u16).contains(&m.row)
            {
                *at = usize::from(m.row - first);
            }
        } else if let Some(c) = match m.kind {
            MouseEventKind::ScrollUp => Some(KeyCode::PageUp),
            MouseEventKind::ScrollDown => Some(KeyCode::PageDown),
            _ => None,
        } {
            self.key(th, KeyEvent::from(c), area);
        }
        false
    }

    fn paste(&mut self, text: &str) {
        if let View::Box(to, cur) = &mut self.view {
            self.said = None;
            put(to, cur, &pasted(text, false));
        }
    }
}

/// A command as it runs, with a character that would not show as its code.
fn whole(text: &str, w: usize, st: Style) -> Vec<Line<'static>> {
    many(&crate::layout::restore::escaped(text), w, "", st)
}

/// `text` from its line `top` on in `room` rows, the last one saying how much is left.
fn cut(th: &Theme, text: Vec<Line<'static>>, top: usize, room: usize) -> Vec<Line<'static>> {
    let left = text.len().saturating_sub(top);
    if left <= room || room == 0 {
        return text.into_iter().skip(top).take(room).collect();
    }
    let mut out: Vec<Line<'static>> = text.into_iter().skip(top).take(room - 1).collect();
    out.push(crate::chrome::more(th, left - (room - 1)));
    out
}

/// The plain name of `option`, or the option itself when no setting has it.
fn name_of(option: &str) -> String {
    super::ALL
        .iter()
        .find(|s| s.option == option)
        .map_or_else(|| pick::clean(option), |s| s.name.into())
}

/// The button that puts `f` right, and what it does.
fn fix(f: &Found) -> Option<(&'static str, String)> {
    let named = |s: &Setting, v: &str| format!("{} to {}", s.name, s.shown(v));
    match f.fix {
        Fix::Default(s) => Some(("Use the default", format!("Sets {}. The others stay.", named(s, s.default)))),
        Fix::Meant(s) => Some(("Use the right name", format!("Sets {}. The others stay.", named(s, &f.now)))),
        Fix::None => None,
    }
}

fn read() -> Result<(Vec<Entry>, Vec<Found>), String> {
    let mut wrong = super::wrong(&crate::data::every_global()?);
    // what stops the hooks comes first
    wrong.sort_by_key(|f| !f.fails);
    Ok((super::entries()?, wrong))
}

pub(super) fn main() -> i32 {
    let mode = std::env::var("COCKPIT_PANEL_MODE").ok();
    let made = crate::panel::tablet_mode(mode.as_deref(), crate::panel::is_termux())
        .and_then(|tablet| read().map(|(all, wrong)| Screen::new(all, wrong, tablet)));
    let mut s = match made {
        Ok(s) => s,
        Err(why) => {
            crate::out::err_line(format_args!("cockpit-tui: {why}"));
            return 1;
        }
    };
    // a popup whose window is killed leaves a tty that reads EOF forever
    crate::backend::exit_on_hangup(|| crate::backend::restore(crate::backend::Screen::Stdout, true));
    let th = Theme::load();
    if event::poll(std::time::Duration::ZERO).is_err() {
        crate::out::err_line("cockpit-tui: settings: no usable terminal");
        return 1;
    }
    let mut term = match crate::backend::init(true, true) {
        Ok(t) => t,
        Err(e) => {
            crate::out::err_line(format_args!("cockpit-tui: settings: {e}"));
            return 1;
        }
    };
    let start = std::time::Instant::now();
    let ms = || start.elapsed().as_millis() as u64;
    // an Enter closed it: the next one would land in the pane under the popup
    let mut leaving = false;
    let code = loop {
        let size = term.size().unwrap_or_default();
        let area = Rect::new(0, 0, size.width, size.height);
        if s.todo.is_some() {
            s.said = Some(Ok(format!("Saving{}", th.g.ellipsis)));
        }
        s.fit(&th, area);
        if term.draw(|f| s.render(f, &th)).is_err() {
            break 1;
        }
        s.wait.frame(s.shown(), ms(), TAP_GUARD_MS);
        if leaving && s.wait.over() {
            break 0;
        }
        if s.todo.is_some() {
            s.run();
            // a key typed meanwhile was meant for the screen before
            crate::backend::flush_input();
            continue;
        }
        if let Some(wait) = s.wait.looks_for(ms()) {
            let unread = crate::backend::wake_unread();
            match event::poll(std::time::Duration::from_millis(wait)) {
                Ok(true) => {}
                Ok(false) => {
                    s.wait.no_input(ms(), unread);
                    continue;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break 1,
            }
        }
        let closes = match event::read() {
            Ok(Event::Key(k)) if k.kind != KeyEventKind::Release => {
                let enter = k.code == KeyCode::Enter;
                if enter && !s.wait.takes_enter(ms()) || leaving {
                    continue;
                }
                let closes = s.key(&th, k, area);
                if enter && closes {
                    s.wait.start(ms());
                    leaving = true;
                    continue;
                }
                if !enter && matches!(s.view, View::Box(..)) && matches!(k.code, KeyCode::Char(_)) {
                    s.wait.typed(s.shown());
                }
                closes
            }
            Ok(Event::Mouse(m)) if !leaving => s.mouse(&th, m, area, ms()),
            Ok(Event::Paste(text)) if !leaving => {
                s.paste(&text);
                if matches!(s.view, View::Box(..)) {
                    s.wait.typed(s.shown());
                }
                false
            }
            Ok(_) => false,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => false,
            Err(_) => break 1,
        };
        if closes {
            break 0;
        }
    };
    drop(term);
    crate::backend::restore(crate::backend::Screen::Stdout, true);
    code
}
