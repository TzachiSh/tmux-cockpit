//! `cockpit-tui settings screen` (#3130): every setting in a tree of groups to search, with its value, its
//! default and where the value comes from. A button row changes the chosen one, resets it, or resets all (#3133),
//! checks every value again and puts one problem right at a time (#3137), and takes the changed ones to a file
//! and back (#3166).
use super::carry::{self, Offer, Out};
use super::claude::{self, Part, Preview};
use super::saved::{self, Undo, Values};
use super::{Change, Entry, Fix, Found, Setting};
use crate::buttons::{self, Button, TAP_GUARD_MS, Wait};
use crate::chrome::{self, Hit};
use crate::panel::app::{edit, pasted, put};
use crate::panel::view::{cursor_style, many, typed};
use crate::pick::{self, Look, Opts, Outcome, Pick, Row};
use crate::theme::{Glyphs, Theme};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};
use unicode_width::UnicodeWidthStr;

/// The list keeps this many rows, whatever the lines below it need.
const LIST_MIN: usize = 3;
/// From this height on there is a blank line above the list.
const TALL: u16 = 30;
/// The most columns of a text that has the whole screen.
const PAGE: u16 = 86;
/// The rows of the text under the list, whatever it says. A change may take more of the list's.
const TEXT: usize = 5;
/// The columns of a fact's name before what it says.
const FACT: usize = 10;
/// How often the loop looks whether `install.sh` answered, in ms.
const LOOK_MS: u64 = 100;
/// The most columns of a name, its indent with it.
const NAME: usize = 40;

struct Group {
    name: &'static str,
    about: &'static str,
    inside: &'static [Group],
}

const fn group(name: &'static str, about: &'static str) -> Group {
    Group { name, about, inside: &[] }
}

/// These two list settings that have a group of their own too, are open from the start, and are left out when they
/// are empty.
const PROBLEMS: Group = group("Problems", "What the check says is wrong. A setting here is in its own group too.");
const CHANGED: Group = group(
    "Changed by you",
    "Every setting with another value than its default. Each is in its own group too.",
);
const CLAUDE: Group = group(
    "Claude Code",
    "Cockpit's own entries in Claude Code, for each of its config folders.",
);
/// The groups as they are shown.
const TREE: [Group; 10] = [
    group(super::KEYS, "The keys after the prefix that open cockpit's screens."),
    group(super::LOOK, "Cockpit's status bar, its icons and its places to tap."),
    group(super::WINDOWS, "How large the popups are, and what opens a file."),
    group(super::PANEL, "How the panel looks, how hard its Claude thinks and what it keeps."),
    group(super::ACCOUNTS, "When cockpit switches to another account, and when it warns."),
    group(super::LAYOUTS, "How often cockpit saves your windows, and how many saves it keeps."),
    group(super::TMUX, "Options of tmux itself that cockpit needs and does not set."),
    CLAUDE,
    Group {
        name: "Advanced",
        about: "Settings that few people need: the hooks, the colours and the download.",
        inside: &[
            group(super::BACKGROUND, "What the hooks do, and what runs while no screen is open."),
            group(
                super::COLOURS,
                "The colours of the bar and the screens, for a dark and a light terminal.",
            ),
            group(super::DOWNLOAD, "Which cockpit-tui is fetched, and from where."),
        ],
    },
    Group {
        name: "Only to look at",
        about: "What changes cockpit too, but is no setting of it.",
        inside: &[
            group(
                super::ENVIRONMENT.0,
                "Environment variables that cockpit reads, as tmux passes them on.",
            ),
            group(
                super::FILES.0,
                "Cockpit's folders, and the files it reads: whether each is there, never what is in them.",
            ),
            group(super::FIXED.0, "Limits that no setting moves."),
        ],
    },
];

/// One row of the list, with how deep it is in the tree.
#[derive(Clone, Copy)]
enum Node {
    Group(&'static Group, usize),
    /// An index into `all`.
    Setting(usize, usize),
    /// An index into `wrong`, for an option that is no setting.
    Stray(usize, usize),
    /// An index into `parts`.
    Part(usize, usize),
    /// The group of what a search found under it: the group it is in, if any, and its own name.
    Found(&'static str, &'static str),
    Gap,
}

impl Node {
    fn depth(self) -> usize {
        match self {
            Node::Group(_, d) | Node::Setting(_, d) | Node::Stray(_, d) | Node::Part(_, d) => d,
            Node::Found(..) | Node::Gap => 0,
        }
    }

    /// A row that is only read is never chosen.
    fn only_read(self) -> bool {
        matches!(self, Node::Found(..) | Node::Gap)
    }
}

/// What a button does, with all that its press needs: no press looks for a setting that may not be there.
enum Act {
    /// Opens or closes a group.
    Turn(&'static Group, usize),
    Show(View),
    /// Shows the command typed for the setting, before it is saved.
    GoOn(&'static Setting, String, Option<String>),
    Make(Do),
    /// Lists what a reset of all changes.
    ResetAll,
    /// Lists what an export writes.
    Export,
    /// Reads the file named and lists what its import changes.
    Read(String),
    /// Whether the command of the file is taken too.
    Take(bool),
    /// Reads every value again and shows what is wrong.
    Check,
    Back,
}

/// What is open. A view about a setting holds it: the chosen row can be another one after a read.
enum View {
    List,
    /// A row's text alone.
    Whole,
    /// The value of tmux.conf that the saved one hides, beside it.
    Both(&'static Setting),
    /// The words of a setting, and the chosen one.
    Words(&'static Setting, usize),
    /// A box, its cursor, and the misspelt option as in a command.
    Box(&'static Setting, String, usize, Option<String>),
    /// A command, before it is saved, and the misspelt option that has it now, if one does.
    Command(&'static Setting, String, Option<String>),
    /// What a button said, whole.
    Answer(Result<String, String>),
    /// What a reset of all changes.
    All(Vec<Undo>),
    /// The buttons for all settings.
    More,
    /// What an export writes, and the box for its file.
    Export(Out, String, usize),
    /// The box for the file of an import.
    Import(String, usize),
    /// The command in the file of an import, which has a yes of its own.
    Runs(Offer),
    /// What the import changes.
    Changes(Offer),
    /// What a repair of cockpit's entries in Claude Code changes.
    Repair(Box<Preview>),
}

impl View {
    /// The text and the cursor of a box.
    fn typed(&self) -> Option<(&str, usize)> {
        match self {
            View::Box(_, text, cur, _) | View::Export(_, text, cur) | View::Import(text, cur) => Some((text, *cur)),
            _ => None,
        }
    }

    fn typed_mut(&mut self) -> Option<(&mut String, &mut usize)> {
        match self {
            View::Box(_, text, cur, _) | View::Export(_, text, cur) | View::Import(text, cur) => Some((text, cur)),
            _ => None,
        }
    }

    /// Whether it stands under the list or beside it, which stays in sight.
    fn with_list(&self) -> bool {
        matches!(self, View::List | View::Words(..) | View::Box(..))
    }

    /// Whether the first button takes many settings or a command from elsewhere, or writes to Claude Code's own file,
    /// so that a safe one is lit.
    fn asks(&self) -> bool {
        match self {
            View::Changes(offer) => !offer.changes.is_empty(),
            _ => matches!(self, View::All(_) | View::Runs(_) | View::Repair(_)),
        }
    }

    /// Whether it is read to its end before the button that takes it comes. [`Screen::buttons`] and
    /// [`Screen::feet`] do the rest for each of them.
    fn read_first(&self) -> bool {
        matches!(self, View::Command(..) | View::All(_) | View::Runs(_) | View::Changes(_))
    }
}

/// A change that the loop makes once the screen says so.
enum Do {
    Set(&'static str, String),
    /// A misspelt option, the setting it means and its value.
    Meant(String, &'static str, String),
    Reset(Vec<String>),
    Export(Values, String),
    Import(Vec<(&'static Setting, String)>),
    /// Asks `install.sh` what a repair would change, and shows it.
    Preview(Part, claude::Fix),
    /// The repair of the open view.
    Repair,
}

/// The list with its search, its text and the footer keep this many rows before the buttons get theirs.
const LIST_ROOM: usize = 20;

struct Screen {
    /// The search line and the scrolling. Its rows are those of `nodes`.
    pick: Pick,
    nodes: Vec<Node>,
    /// The open group of each level of the tree.
    open: [Option<&'static str>; 2],
    /// Which of [`PROBLEMS`] and [`CHANGED`] are open, each by itself.
    own: Vec<&'static str>,
    /// The chosen row from before a search.
    kept: Place,
    /// A group was opened just now, so what is in it has to come on the screen.
    opened: bool,
    all: Vec<Entry>,
    wrong: Vec<Found>,
    /// What `all` was made from, so that a button changes nothing the user did not see.
    saw: saved::Saw,
    /// Cockpit's entries in Claude Code, and what gives them while `install.sh` is asked.
    parts: Vec<Part>,
    look: Option<Receiver<Vec<Part>>>,
    /// Looks at one Claude folder after a repair: its row, whether claude is asked, and the answer to come.
    again: Vec<(Part, bool, Receiver<Vec<Part>>)>,
    /// What a check said while `install.sh` was asked, and the row it left the light on: it is said again with
    /// the answer, unless the user went on by then.
    asked: Option<(String, Place)>,
    /// Places to tap in place of keys.
    tablet: bool,
    view: View,
    /// The name of the button that was lit, and where: see [`Screen::lit`].
    light: Option<(Spot, &'static str)>,
    /// The first line of a text that is longer than its room, and where that text was.
    top: usize,
    top_at: Option<Spot>,
    /// Whether the last line of the command was on screen: before that it cannot be saved.
    read: bool,
    /// What the last change did, or why it did not, until the next key.
    said: Option<Result<String, String>>,
    todo: Option<Do>,
    /// How many changes were tried, so that each one is a new screen for [`Wait`].
    tries: usize,
    wait: Wait<Seen>,
}

/// A row by the group it stands in and its own name, as its number changes with the values.
type Place = (&'static str, String);

/// The view and the row, or the setting it holds, that buttons belong to.
type Spot = (std::mem::Discriminant<View>, Place);

/// What a second Enter or tap must not answer unread: the view, whether its command was read to the end, the
/// changes tried and the help.
type Seen = (std::mem::Discriminant<View>, bool, usize, bool);

/// A variable that is set is no change of a setting, and its source says that it is set.
fn changed(e: &Entry) -> bool {
    e.changed && !e.option.is_empty()
}

fn is_own(g: &Group) -> bool {
    [PROBLEMS.name, CHANGED.name].contains(&g.name)
}

/// What a text is about, then what it says, in lines of `w`.
fn fact(th: &Theme, name: &str, says: &str, w: usize, st: Style) -> Vec<Line<'static>> {
    named(th, name, many(says, w.saturating_sub(FACT), "", st))
}

fn named(th: &Theme, name: &str, mut lines: Vec<Line<'static>>) -> Vec<Line<'static>> {
    for (i, l) in lines.iter_mut().enumerate() {
        let name = if i == 0 { name } else { "" };
        l.spans.insert(0, Span::styled(format!("{name:<FACT$}"), Style::new().fg(th.meta)));
    }
    lines
}

/// The columns of a name, its indent with it, in a row of `w`: the value comes after them.
fn name_cells(w: usize) -> usize {
    (w.saturating_sub(2) * 3 / 5).min(NAME)
}

/// `text` in `w` columns, cut or filled up.
fn cell(th: &Theme, text: &str, w: usize) -> String {
    let text = th.g.trunc(text, w);
    let gap = w.saturating_sub(text.width());
    text + &" ".repeat(gap)
}

fn whole_text() -> Button<Act> {
    let line = "Shows all of its text. Nothing here changes it.";
    button(Act::Show(View::Whole), "Show whole", line.into())
}

/// The mark of a group: open or folded.
fn fold_mark(g: &Glyphs, open: bool) -> &'static str {
    match (open, g.ascii) {
        (true, false) => "▾",
        (true, true) => "v",
        (false, false) => "▸",
        (false, true) => ">",
    }
}

fn button(act: Act, name: &'static str, line: String) -> Button<Act> {
    Button {
        act,
        name,
        now: String::new(),
        line,
        whole: String::new(),
        twice: false,
        opens: false,
    }
}

impl Screen {
    fn new(all: Vec<Entry>, wrong: Vec<Found>, saw: saved::Saw, tablet: bool) -> Self {
        let opts = Opts {
            title: "Settings".into(),
            fact: String::new(),
            header: String::new(),
            preview: None,
            copy: false,
        };
        let pick = Pick::new(vec![], &opts, None);
        let mut s = Self {
            pick,
            nodes: vec![],
            open: [None; 2],
            own: vec![PROBLEMS.name, CHANGED.name],
            kept: ("", String::new()),
            opened: false,
            all,
            wrong,
            saw,
            parts: vec![],
            look: None,
            again: vec![],
            asked: None,
            tablet,
            view: View::List,
            light: None,
            top: 0,
            top_at: None,
            read: false,
            said: None,
            todo: None,
            tries: 0,
            wait: Wait::default(),
        };
        let (parts, look) = claude::look();
        (s.parts, s.look) = (parts, Some(look));
        s.list();
        s
    }

    fn shown(&self) -> Seen {
        (std::mem::discriminant(&self.view), self.read, self.tries, self.pick.help.is_some())
    }

    /// The setting that the open view is about.
    fn held(&self) -> Option<&'static Setting> {
        match self.view {
            View::Both(s) | View::Words(s, _) | View::Box(s, ..) | View::Command(s, ..) => Some(s),
            View::List | View::Whole | View::Answer(_) | View::All(_) | View::Repair(_) => None,
            View::More | View::Export(..) | View::Import(..) | View::Runs(_) | View::Changes(_) => None,
        }
    }

    /// The setting of the open view, as it was read last. The list and a row's text are about the chosen row.
    fn entry(&self) -> Option<&Entry> {
        match (&self.view, self.chosen()) {
            (View::List | View::Whole, Some(Node::Setting(i, _))) => self.all.get(i),
            _ => self.held().and_then(|s| self.all.iter().find(|e| e.option == s.option)),
        }
    }

    fn show(&mut self, view: View) {
        (self.view, self.light, self.top, self.read) = (view, None, 0, false);
    }

    fn spot(&self) -> Spot {
        let place = match &self.view {
            View::Repair(p) => ("", p.part.name.clone()),
            _ => self.held().map_or_else(|| self.place(self.pick.sel), |s| ("", s.name.into())),
        };
        (std::mem::discriminant(&self.view), place)
    }

    /// The lit button. A light belongs to the view and the row it was set on: anywhere else, and when its
    /// button is gone, the first button is lit, or a safe one where [`View::asks`].
    fn lit(&self) -> usize {
        let light = self.light.as_ref().filter(|(at, _)| *at == self.spot());
        light
            .and_then(|(_, name)| self.buttons().iter().position(|b| b.name == *name))
            .unwrap_or_else(|| usize::from(self.view.asks()).min(self.buttons().len().saturating_sub(1)))
    }

    fn light(&mut self, i: usize) {
        self.light = self.buttons().get(i).map(|b| (self.spot(), b.name));
    }

    /// Forgets the light of a row that was left, so it is not there again on the way back, and how far its text
    /// was scrolled.
    fn forget_row(&mut self) {
        let spot = Some(self.spot());
        if self.top_at != spot {
            (self.top, self.top_at) = (0, spot);
        }
        if self.light.as_ref().is_some_and(|(at, _)| *at != self.spot()) {
            self.light = None;
        }
    }

    /// To the list, or from a command to the box with its text.
    fn back(&mut self) {
        let to = match &self.view {
            View::Command(s, text, from) => View::Box(s, text.clone(), text.len(), from.clone()),
            _ => View::List,
        };
        self.show(to);
    }

    /// Whether `←` and `→` belong to the view: they walk the tree, open a setting's whole text and close it, or
    /// move the cursor of the box. In any other view they move between the buttons, as Tab does everywhere.
    fn has_arrows(&self) -> bool {
        matches!(self.view, View::List | View::Whole | View::Answer(_)) || self.view.typed().is_some()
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

    /// The buttons now: of a text that was not read to its end, only the way back.
    fn buttons(&self) -> Vec<Button<Act>> {
        let mut all = self.every_button();
        if self.view.read_first() && !self.read {
            all.drain(..all.len() - 1);
            all[0].line = "Read to its end first: PgDn shows more.".into();
        }
        all
    }

    fn every_button(&self) -> Vec<Button<Act>> {
        let e = self.entry();
        let s = e.and_then(|e| e.setting);
        let when = s.map(|s| self.counts(s)).unwrap_or_default();
        let mut all = vec![];
        match (&self.view, e, s) {
            (View::List, Some(e), s) => {
                let fix = self.wrong(e).and_then(fix);
                match s {
                    Some(s) if s.change != Change::Never => {
                        let fixes = fix.is_some();
                        all.extend(fix);
                        let opens = !s.allowed.words().is_empty();
                        let how = if opens {
                            "Shows the values to pick from."
                        } else {
                            "Opens a box to type the value in."
                        };
                        all.push(Button {
                            opens,
                            ..button(Act::Show(self.change(e, s)), "Change", how.into())
                        });
                        // without a saved value it would do what the fix does
                        all.extend(self.reset(e).filter(|_| !fixes || e.back.is_some()));
                    }
                    _ => all.push(whole_text()),
                }
                all.push(self.check());
                all.push(more());
            }
            (View::List, None, _) => {
                match self.chosen() {
                    Some(Node::Group(g, d)) if self.is_open(g, d) => {
                        all.push(button(Act::Turn(g, d), "Close group", format!("Closes {}.", g.name)));
                    }
                    Some(Node::Group(g, d)) => all.push(button(Act::Turn(g, d), "Open", format!("Shows what is in {}.", g.name))),
                    Some(Node::Stray(i, _)) => all.extend(fix(&self.wrong[i])),
                    Some(Node::Part(i, _)) => {
                        let p = &self.parts[i];
                        all.push(match p.fix {
                            Some(fix) => {
                                let act = Act::Make(Do::Preview(p.clone(), fix));
                                button(act, "Show the change", "Shows what would change first. Nothing is written.".into())
                            }
                            None => whole_text(),
                        });
                    }
                    _ => {}
                }
                all.push(self.check());
                all.push(more());
            }
            (View::Whole | View::Answer(_), ..) => all.push(button(Act::Back, buttons::BACK, String::new())),
            (View::Both(_), Some(e), Some(s)) => {
                all.push(self.leave());
                all.extend(self.reset(e).map(|b| Button {
                    name: "Use the one from tmux.conf",
                    ..b
                }));
                all.push(button(Act::Show(self.change(e, s)), "Change", "Another value, saved here.".into()));
            }
            (View::Words(_, at), _, Some(s)) => {
                all.extend(s.allowed.words().get(*at).map(|(word, _)| {
                    let line = format!("Saves {word}. It counts {when}.");
                    button(Act::Make(Do::Set(s.option, word.to_string())), "Use it", line)
                }));
                all.push(self.leave());
            }
            (View::Box(_, text, _, from), _, Some(s)) if s.change == Change::AfterShowing => {
                all.push(button(
                    Act::GoOn(s, text.clone(), from.clone()),
                    "Go on",
                    "Shows the whole command before it is saved.".into(),
                ));
                all.push(self.leave());
            }
            (View::Box(_, text, ..), _, Some(s)) => {
                let make = Act::Make(Do::Set(s.option, s.typed(text)));
                all.push(button(make, "Save", format!("Saves it. It counts {when}.")));
                all.push(self.leave());
            }
            (View::Command(s, text, from), ..) => {
                let (name, line) = match text.as_str() {
                    "" => ("Unset it", format!("It counts {when}.")),
                    _ => ("Save this command", format!("Cockpit runs it as it is. It counts {when}.")),
                };
                let make = match from {
                    Some(from) => Do::Meant(from.clone(), s.option, text.clone()),
                    None => Do::Set(s.option, text.clone()),
                };
                all.push(button(Act::Make(make), name, line));
                all.push(button(
                    Act::Back,
                    buttons::BACK,
                    "To the box, with its text. Nothing is saved.".into(),
                ));
            }
            (View::Repair(p), ..) => {
                let (name, line) = p.fix.button();
                all.push(button(Act::Make(Do::Repair), name, line.into()));
                all.push(self.leave());
            }
            (View::All(list), ..) => {
                let n = list.len();
                let s = if n == 1 { "" } else { "s" };
                let make = Act::Make(Do::Reset(list.iter().map(|u| u.option.clone()).collect()));
                all.push(button(make, "Reset them", format!("Changes {n} setting{s} at once.")));
                all.push(self.leave());
            }
            (View::More, ..) => {
                all.push(button(
                    Act::Export,
                    "Export",
                    "Lists the changed settings, to write them to a file.".into(),
                ));
                let import = Act::Show(View::Import(FILE.into(), FILE.len()));
                all.push(button(
                    import,
                    "Import",
                    "Takes settings from a file, after a list and a question.".into(),
                ));
                self.reset_all(&mut all);
                all.push(self.leave());
            }
            (View::Export(out, text, _), ..) => {
                if !out.set.is_empty() {
                    let make = Act::Make(Do::Export(out.set.clone(), text.clone()));
                    all.push(button(make, "Write it", "A file that is there is never replaced.".into()));
                }
                all.push(self.leave());
            }
            (View::Import(text, _), ..) => {
                let line = "Shows what would change. Nothing is saved before you say so.";
                all.push(button(Act::Read(text.clone()), "Go on", line.into()));
                all.push(self.leave());
            }
            (View::Runs(_), ..) => {
                all.push(button(
                    Act::Take(true),
                    "Take it too",
                    "Cockpit runs it as it is. The list comes next.".into(),
                ));
                all.push(button(
                    Act::Take(false),
                    "Leave it out",
                    "The list of the other changes comes next.".into(),
                ));
                all.push(button(
                    Act::Back,
                    "Import nothing",
                    "The import ends here, and nothing changes.".into(),
                ));
            }
            (View::Changes(offer), ..) => {
                let n = offer.changes.len();
                if n > 0 {
                    let s = if n == 1 { "" } else { "s" };
                    let make = Act::Make(Do::Import(offer.changes.clone()));
                    all.push(button(make, "Import them", format!("Changes {n} setting{s} at once.")));
                }
                all.push(self.leave());
            }
            _ => all.push(self.leave()),
        }
        all
    }

    /// The button that changes nothing.
    fn leave(&self) -> Button<Act> {
        let name = if self.view.asks() { buttons::NO } else { buttons::BACK };
        button(Act::Back, name, "Nothing changes.".into())
    }

    fn check(&self) -> Button<Act> {
        let on = matches!(self.chosen(), Some(Node::Group(g, _)) if g.name == PROBLEMS.name);
        let name = if on { "Check again" } else { "Check all" };
        button(Act::Check, name, "Reads every value again, and changes nothing.".into())
    }

    /// Where Change leads.
    fn change(&self, e: &Entry, s: &'static Setting) -> View {
        let words = s.allowed.words();
        if e.hides.is_some() && matches!(self.view, View::List) {
            View::Both(s)
        } else if words.is_empty() {
            let text = s.typed(e.raw.as_deref().unwrap_or_default());
            let end = text.len();
            View::Box(s, text, end, None)
        } else {
            View::Words(s, words.iter().position(|(w, _)| Some(*w) == e.raw.as_deref()).unwrap_or(0))
        }
    }

    fn reset(&self, e: &Entry) -> Option<Button<Act>> {
        let s = e.setting?;
        let line = match &e.back {
            Some((then, "default")) => format!("Back to {then}, the default."),
            Some((then, from)) => format!("Back to {then}, from {from}."),
            None if e.changed => format!("Saves {}, the default. tmux.conf still says {}.", s.shown(s.default), e.now),
            None => return None,
        };
        let make = match e.back {
            Some(_) => Do::Reset(vec![s.option.into()]),
            None => Do::Set(s.option, s.default.into()),
        };
        Some(button(Act::Make(make), "Reset", line))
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

    fn act(&mut self, act: Act) {
        match act {
            Act::Back => self.back(),
            Act::Turn(g, depth) => self.turn(g, depth),
            Act::Show(view) => self.show(view),
            Act::ResetAll => self.list_all(),
            Act::Export => match self.read() {
                Ok(()) => {
                    let name = free(FILE);
                    let end = name.len();
                    self.show(View::Export(carry::gather(&self.saw), name, end));
                }
                Err(why) => self.said = Some(Err(why)),
            },
            Act::Read(name) => match self.offer(&name) {
                Ok(offer) => self.show(offer),
                Err(why) => {
                    self.said = Some(Err(why));
                    self.tries += 1;
                }
            },
            Act::Take(too) => {
                if let View::Runs(mut offer) = std::mem::replace(&mut self.view, View::List) {
                    offer.changes.retain(|c| too || !carry::runs(c));
                    self.show(View::Changes(offer));
                }
            }
            Act::Check => self.check_all(),
            Act::Make(change) => self.todo = Some(change),
            Act::GoOn(s, text, from) => match saved::not_taken(s.option, &text) {
                Some(why) => {
                    self.said = Some(Err(why));
                    self.tries += 1;
                }
                None => self.show(View::Command(s, text, from)),
            },
        }
    }

    /// Reads every value again, says what it found and shows it.
    fn check_all(&mut self) {
        if let Err(why) = self.read() {
            self.said = Some(Err(why));
            return;
        }
        self.look = Some(claude::look().1);
        self.again.clear();
        self.tell();
    }

    /// Says what is wrong and shows it.
    fn tell(&mut self) {
        let n = self.wrong.len() + self.parts.iter().filter(|p| is_wrong(p)).count();
        let fine = super::ALL.iter().filter(|s| !self.wrong.iter().any(|f| f.option == s.option));
        let mut said = match n {
            0 => format!("All {} settings are fine.", super::ALL.len()),
            1 => format!("1 problem, {} settings are fine.", fine.count()),
            _ => format!("{n} problems, {} settings are fine.", fine.count()),
        };
        if n > 0 {
            self.go_into(PROBLEMS.name);
            self.go_back(&("", PROBLEMS.name.into()));
        }
        self.light_check();
        self.asked = self.look.is_some().then(|| {
            said.push_str(" Claude Code is still being checked.");
            (said.clone(), self.place(self.pick.sel))
        });
        self.said = Some(Ok(said));
    }

    /// Takes what `install.sh` said of cockpit's entries, once it did.
    fn take_look(&mut self) {
        self.take_again();
        let Some(look) = &self.look else { return };
        match look.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => self.look = None,
            Ok(parts) => {
                self.look = None;
                let place = self.place(self.pick.sel);
                self.parts = parts;
                self.list();
                self.go_back(&place);
            }
        }
        let asked = self.asked.take();
        let still = |(text, at): (String, Place)| {
            let same = matches!(&self.said, Some(Ok(t)) if *t == text);
            same && matches!(self.view, View::List) && self.place(self.pick.sel) == at
        };
        if asked.is_some_and(still) {
            self.tell();
        }
    }

    /// Takes the answers of [`Self::look_again`] that are there.
    fn take_again(&mut self) {
        let mut new = vec![];
        self.again.retain(|(of, _, look)| match look.try_recv() {
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => false,
            Ok(parts) => {
                new.push((of.clone(), parts));
                false
            }
        });
        if new.is_empty() {
            return;
        }
        let place = self.place(self.pick.sel);
        for (of, parts) in new {
            for row in self.parts.iter_mut().filter(|p| p.beside(&of)) {
                match parts.iter().find(|p| p.name == row.name) {
                    Some(p) => *row = p.clone(),
                    None => row.has_hooks(),
                }
            }
        }
        self.list();
        self.go_back(&place);
    }

    /// Has `install.sh` look again at the folder of `of`, while the screen goes on. Claude is asked only when the
    /// mod is what `fix` is about.
    fn look_again(&mut self, of: &Part, fix: claude::Fix) {
        // what was asked before the change may be of the file before it
        if self.look.is_some() {
            self.look = Some(claude::look().1);
        }
        let mut ask = matches!(fix, claude::Fix::Mod | claude::Fix::ModOff);
        self.again.retain(|(old, asks, _)| {
            let beside = old.beside(of);
            ask |= beside && *asks;
            !beside
        });
        self.again.push((of.clone(), ask, of.folder.look_again(ask)));
    }

    /// Shows what a repair would change.
    fn preview(&mut self, part: &Part, fix: claude::Fix) {
        self.said = match Preview::of(part, fix) {
            Ok(p) if p.has_work() => {
                self.said = None;
                self.show(View::Repair(Box::new(p)));
                return;
            }
            Ok(p) => Some(Ok(p.said)),
            Err(why) => Some(Err(why)),
        };
        self.look_again(part, fix);
    }

    /// Makes the repair that is shown.
    fn repair(&mut self) {
        let View::Repair(p) = std::mem::replace(&mut self.view, View::List) else {
            return;
        };
        self.show(View::List);
        let made = p.make();
        if made.is_ok() {
            let place = self.place(self.pick.sel);
            self.parts.iter_mut().filter(|old| old.name == p.part.name).for_each(Part::looking);
            self.list();
            self.go_back(&place);
        }
        self.said = Some(made);
        self.look_again(&p.part, p.fix);
    }

    /// The light stays on the button that was pressed, on whatever row it is now.
    fn light_check(&mut self) {
        let at = self.buttons().iter().position(|b| matches!(b.act, Act::Check));
        self.light(at.unwrap_or(0));
    }

    /// The whole tree again, with this one of the own groups open and those of the tree closed.
    fn go_into(&mut self, group: &'static str) {
        self.pick.query.clear();
        self.open = [None; 2];
        if !self.own.contains(&group) {
            self.own.push(group);
        }
        self.opened = true;
        self.list();
    }

    /// Presses the lit button.
    fn press(&mut self) {
        let lit = self.buttons().into_iter().nth(self.lit());
        if matches!(self.view, View::List) {
            // what it did shows from its first line
            self.top = 0;
        }
        if let Some(b) = lit {
            self.act(b.act);
        }
    }

    /// What the import of the file `name` shows first.
    fn offer(&mut self, name: &str) -> Result<View, String> {
        let file = path(name)?;
        self.read()?;
        let offer = carry::offer(&file, &self.saw)?;
        Ok(if offer.changes.iter().any(carry::runs) {
            View::Runs(offer)
        } else {
            View::Changes(offer)
        })
    }

    fn list_all(&mut self) {
        match self.read().and_then(|()| saved::undo()) {
            Ok(list) => self.show(View::All(list)),
            Err(why) => self.said = Some(Err(why)),
        }
    }

    /// Makes the change that a button asked for, and reads every value again.
    fn run(&mut self) {
        self.tries += 1;
        let done = match self.todo.take() {
            None => return,
            Some(Do::Preview(part, fix)) => return self.preview(&part, fix),
            Some(Do::Repair) => return self.repair(),
            // each button that leads here showed the whole value
            Some(Do::Set(option, v)) => saved::set(option, &v, true, Some(&self.saw)).map_err(|no| match no {
                saved::No::ShowFirst(why) | saved::No::Because(why) => why,
            }),
            Some(Do::Reset(options)) => saved::reset(&options, Some(&self.saw)),
            Some(Do::Export(set, name)) => path(&name).and_then(|file| carry::write(&file, set)),
            Some(Do::Import(changes)) => saved::take(&changes, &self.saw),
            Some(Do::Meant(name, option, v)) => saved::meant(&name, option, &v, &self.saw).map_err(|no| match no {
                saved::No::ShowFirst(why) | saved::No::Because(why) => why,
            }),
        };
        match &mut self.view {
            // the name in the box is taken, so it gets a free one
            View::Export(_, name, cur) if done.is_err() => {
                *name = free(name);
                *cur = name.len();
            }
            // the box shows the value of now, and what it saves is no longer what the misspelt option has
            View::Command(s, text, _) if done.is_err() => {
                let (s, text) = (*s, text.clone());
                let end = text.len();
                self.show(View::Box(s, text, end, None));
            }
            // what these show, and what their buttons say, is from before
            View::All(_) | View::Both(_) | View::Changes(_) => self.show(View::List),
            _ if done.is_ok() => self.show(View::List),
            _ => {}
        }
        let done = done.map(|t| t.trim_end().to_string());
        self.said = Some(match self.read() {
            Ok(()) => done,
            // the change was made or refused all the same
            Err(why) => {
                let first = done.unwrap_or_else(|no| no);
                Err(format!("{first} The list still shows the values from before: {why}."))
            }
        });
    }

    /// Reads every value again. A chosen row that is gone gives way to its group, never to another setting.
    fn read(&mut self) -> Result<(), String> {
        let place = self.place(self.pick.sel);
        (self.all, self.wrong, self.saw) = read()?;
        self.list();
        self.go_back(&place);
        Ok(())
    }

    fn wrong(&self, e: &Entry) -> Option<&Found> {
        self.wrong.iter().find(|f| !e.option.is_empty() && f.option == e.option)
    }

    /// The rows right under a group.
    fn under(&self, g: &Group, depth: usize) -> Vec<Node> {
        let of = |is: &dyn Fn(&Entry) -> bool| {
            let found = self.all.iter().enumerate().filter(|(_, e)| is(e));
            found.map(|(i, _)| Node::Setting(i, depth)).collect()
        };
        if g.name == PROBLEMS.name {
            let row = |(i, f): (usize, &Found)| match self.all.iter().position(|e| e.option == f.option) {
                Some(at) => Node::Setting(at, depth),
                None => Node::Stray(i, depth),
            };
            let parts = (0..self.parts.len()).filter(|&i| is_wrong(&self.parts[i]));
            let rows = self.wrong.iter().enumerate().map(row);
            rows.chain(parts.map(|i| Node::Part(i, depth))).collect()
        } else if g.name == CLAUDE.name {
            (0..self.parts.len()).map(|i| Node::Part(i, depth)).collect()
        } else if g.name == CHANGED.name {
            of(&changed)
        } else {
            of(&|e| e.group.0 == g.name)
        }
    }

    /// Every setting in a group, those of the groups inside it too.
    fn holds(&self, g: &Group) -> Vec<Node> {
        let inside = g.inside.iter().flat_map(|g| self.holds(g));
        self.under(g, 0).into_iter().chain(inside).collect()
    }

    fn is_open(&self, g: &Group, depth: usize) -> bool {
        self.own.contains(&g.name) || self.open[depth] == Some(g.name)
    }

    fn branch(&self, g: &'static Group, depth: usize, out: &mut Vec<Node>) {
        out.push(Node::Group(g, depth));
        if self.is_open(g, depth) {
            for inner in g.inside {
                self.branch(inner, depth + 1, out);
            }
            out.extend(self.under(g, depth + 1));
        }
    }

    fn tree(&self) -> Vec<Node> {
        let mut out = vec![];
        for g in [&PROBLEMS, &CHANGED] {
            if !self.under(g, 0).is_empty() {
                self.branch(g, 0, &mut out);
            }
        }
        if !out.is_empty() {
            out.push(Node::Gap);
        }
        for g in &TREE {
            self.branch(g, 0, &mut out);
        }
        out
    }

    /// What the search finds, each setting under its group.
    fn found(&self) -> Vec<Node> {
        let q = self.pick.query.to_lowercase();
        let mut out = vec![];
        let mut add = |of: &'static str, g: &'static Group| {
            let rows = self.under(g, 0).into_iter().filter(|n| {
                let text = match *n {
                    Node::Setting(i, _) => {
                        let e = &self.all[i];
                        format!("{} {} {} {}", e.name, e.option, g.name, e.about)
                    }
                    Node::Part(i, _) => format!("{} {} {}", self.parts[i].name, g.name, self.parts[i].about),
                    _ => return false,
                };
                text.to_lowercase().contains(&q)
            });
            let rows: Vec<Node> = rows.collect();
            if !rows.is_empty() {
                out.push(Node::Found(of, g.name));
                out.extend(rows);
            }
        };
        for g in &TREE {
            add("", g);
            g.inside.iter().for_each(|inner| add(g.name, inner));
        }
        out
    }

    /// Makes the rows anew, after the search or an open group changed.
    fn list(&mut self) {
        self.nodes = if self.pick.query.is_empty() { self.tree() } else { self.found() };
        // what stands there, as `Pick` takes no tap on rows that have just become others
        let row = |i: usize| {
            let (around, own) = self.place(i);
            Row {
                key: format!("{around}\n{own}").into_bytes(),
                text: String::new(),
            }
        };
        self.pick.rows = (0..self.nodes.len()).map(row).collect();
        self.pick.shown = (0..self.nodes.len()).collect();
    }

    fn chosen(&self) -> Option<Node> {
        self.nodes.get(self.pick.sel).copied()
    }

    /// The row of the group that row `at` is in.
    fn parent(&self, at: usize) -> Option<usize> {
        let depth = self.nodes.get(at)?.depth();
        let around = |n: &Node| matches!(n, Node::Found(..)) || matches!(n, Node::Group(_, d) if *d < depth);
        self.nodes[..at].iter().rposition(around)
    }

    fn place(&self, at: usize) -> Place {
        let around = match self.parent(at).map(|p| self.nodes[p]) {
            Some(Node::Group(g, _)) => g.name,
            Some(Node::Found(_, name)) => name,
            _ => "",
        };
        let own = match self.nodes.get(at) {
            Some(Node::Group(g, _)) => g.name.into(),
            Some(Node::Setting(i, _)) => self.all[*i].name.into(),
            Some(Node::Stray(i, _)) => self.wrong[*i].option.clone(),
            Some(Node::Part(i, _)) => self.parts[*i].name.clone(),
            Some(Node::Found(..) | Node::Gap) | None => String::new(),
        };
        (around, own)
    }

    /// Chooses the row at `place`, or else the group it was in, or else the first row.
    fn go_back(&mut self, place: &Place) {
        let find = |is: &dyn Fn(&Place) -> bool| (0..self.nodes.len()).find(|&i| is(&self.place(i)));
        let at = find(&|p| p == place).or_else(|| find(&|p| p.1 == place.0));
        self.pick.sel = at.unwrap_or(0);
        self.step_off(0);
    }

    /// Opens a group or closes it. The light stays on it.
    fn turn(&mut self, g: &'static Group, depth: usize) {
        self.opened = !self.is_open(g, depth);
        if is_own(g) {
            self.own.retain(|n| *n != g.name);
            self.own.extend(self.opened.then_some(g.name));
        } else {
            self.open[depth..].fill(None);
            self.open[depth] = self.opened.then_some(g.name);
        }
        self.list();
        let at = |n: &Node| matches!(n, Node::Group(o, _) if o.name == g.name);
        self.pick.sel = self.nodes.iter().position(at).unwrap_or(0);
    }

    /// From a row that is only read to the next one, on the way from `was`.
    fn step_off(&mut self, was: usize) {
        if self.chosen().is_some_and(Node::only_read) {
            let up = self.pick.sel > 0 && self.pick.sel < was;
            self.pick.sel = if up { self.pick.sel - 1 } else { self.pick.sel + 1 };
        }
    }

    /// A key of the list. Whether it closes the screen.
    fn list_key(&mut self, k: KeyEvent, area: Rect) -> bool {
        let was = self.pick.sel;
        let searched = !self.pick.query.is_empty();
        if k.code == KeyCode::Right && matches!(self.chosen(), Some(Node::Setting(..) | Node::Stray(..) | Node::Part(..))) {
            self.show(View::Whole);
            return false;
        }
        if !searched {
            match (k.code, self.chosen()) {
                (KeyCode::Right, Some(Node::Group(g, d))) => {
                    match self.is_open(g, d) {
                        true => self.pick.sel += 1,
                        false => self.turn(g, d),
                    }
                    return false;
                }
                (KeyCode::Left, Some(Node::Group(g, d))) if self.is_open(g, d) => {
                    self.turn(g, d);
                    return false;
                }
                (KeyCode::Left, Some(_)) => {
                    self.pick.sel = self.parent(was).unwrap_or(was);
                    return false;
                }
                _ => {}
            }
        }
        let before = self.pick.query.clone();
        if self.pick.key(k, area) == Outcome::Cancel {
            return true;
        }
        if self.pick.query != before {
            if !searched {
                self.kept = self.place(was);
            }
            self.list();
            match self.pick.query.is_empty() {
                true => self.go_back(&self.kept.clone()),
                false => (self.pick.sel, self.pick.top) = (0, 0),
            }
        }
        self.step_off(was);
        false
    }

    /// The line over the text of the chosen row: its name, the group it is in, and how many rows are below the list.
    fn rule(&self, th: &Theme, w: usize, more: usize) -> Line<'static> {
        let of = match (self.entry(), self.chosen()) {
            (Some(e), _) => format!(" in {} ", e.group.0),
            (_, Some(Node::Part(..))) => format!(" in {} ", CLAUDE.name),
            _ => String::new(),
        };
        let below = below(more);
        let line = th.g.round.horizontal_top;
        // two cells of line before the name and at least two after it
        let (_, (_, name)) = self.spot();
        if name.is_empty() {
            return Line::styled(line.repeat(w), Style::new().fg(th.faint));
        }
        let name = th.g.trunc(&name, w.saturating_sub(6 + below.width()));
        let left = w.saturating_sub(4 + name.width() + below.width());
        let of = Some(of).filter(|of| of.width() + 4 <= left).unwrap_or_default();
        let (faint, meta) = (Style::new().fg(th.faint), Style::new().fg(th.meta));
        let first = if of.is_empty() { 0 } else { 2 };
        Line::from(vec![
            Span::styled(line.repeat(2), faint),
            Span::styled(format!(" {name} "), chrome::heading(th)),
            Span::styled(line.repeat(first), faint),
            Span::styled(of.clone(), meta),
            Span::styled(line.repeat(left.saturating_sub(first + of.width())), faint),
            Span::styled(below, meta),
        ])
    }

    /// What the setting of the open view is, or else the chosen row, in lines of `w`. Under the list it leaves out
    /// when a change counts, which its button says, and the option.
    fn about(&self, th: &Theme, w: usize) -> Vec<Line<'static>> {
        let (value, needs) = (Style::new().fg(th.value), Style::new().fg(th.needs));
        let e = match (self.entry(), self.chosen()) {
            (Some(e), _) => e,
            (_, Some(Node::Group(g, _))) => return many(g.about, w, "", value),
            (_, Some(Node::Stray(i, _))) => {
                let f = &self.wrong[i];
                let mut out = many(&format!("! It {}: {}.", f.wrong, f.right), w, "", needs);
                out.extend(fact(th, "Now", &super::or_unset(&f.now), w, value));
                return out;
            }
            (_, Some(Node::Part(i, _))) => {
                let p = &self.parts[i];
                // what a button does needs no command to run by hand
                let right = Some(&p.right).filter(|r| p.fix.is_none() && !r.is_empty());
                let now = right.map_or(p.now.clone(), |r| format!("{}: {r}", p.now));
                let about = many(p.about, w, "", value);
                return match is_wrong(p) {
                    // first, as a small screen cuts the end
                    true => [fact(th, "Now", &format!("! {now}."), w, needs), about].concat(),
                    false => [about, fact(th, "Now", &now, w, value)].concat(),
                };
            }
            _ => return vec![],
        };
        let mut out = many(e.about, w, "", value);
        let own = !e.option.is_empty() && !e.changed;
        let was: Vec<&str> = own
            .then_some("the default")
            .into_iter()
            .chain([e.was.as_str()])
            .filter(|w| !w.is_empty())
            .collect();
        let was = if was.is_empty() {
            String::new()
        } else {
            format!(" ({})", was.join(", "))
        };
        // what stands under it has the value of now and the default
        let words = matches!(self.view, View::Words(..) | View::Both(_));
        match self.wrong(e) {
            // first, as a small screen cuts the end
            Some(f) => {
                let now = format!("! {}{was}. It {}: {}.", e.now, f.wrong, f.right);
                out.splice(0..0, fact(th, "Now", &now, w, needs));
            }
            None if words => {}
            None => out.extend(fact(th, "Now", &format!("{}{was}", e.now), w, value)),
        }
        if words {
            return out;
        }
        let all = !self.view.with_list();
        if let Some(s) = e.setting {
            out.extend(fact(th, "Allowed", &s.allowed.to_string(), w, value));
            if !e.default.is_empty() {
                out.extend(fact(th, "Default", &e.default, w, value));
            }
            match s.change {
                Change::Never => out.extend(fact(th, "Change", "in tmux.conf, as this is only shown", w, value)),
                _ if all => out.extend(fact(th, "Counts", &self.counts(s), w, value)),
                _ => {}
            }
        }
        if all && !e.option.is_empty() {
            out.extend(fact(th, "Option", e.option, w, value));
        }
        out
    }

    /// The parts of the frame. An open view has a name of its own.
    fn frame(&self, area: Rect) -> chrome::Areas {
        if self.view.with_list() {
            self.pick.frame(area)
        } else {
            chrome::room(area)
        }
    }

    /// The part of the frame that is the view's own.
    fn part(&self, area: Rect) -> Rect {
        if self.view.with_list() {
            pick::geo(area, &self.pick).part
        } else {
            let body = self.frame(area).body;
            Rect {
                width: body.width.min(PAGE),
                ..body
            }
        }
    }

    fn cols(&self, area: Rect) -> usize {
        usize::from(self.part(area).width)
    }

    /// Gives the lines below the list their room, and keeps the selection on the screen.
    fn fit(&mut self, th: &Theme, area: Rect) {
        self.pick.beside = area.width >= crate::fit::TWO_PARTS_INSIDE;
        let feet = self.feet(th, area).0.len();
        if self.view.read_first() {
            let (n, room) = self.page_room(th, area);
            if !self.read && room > 0 && self.top + room >= n {
                self.read = true;
                self.top = n.saturating_sub(room);
            }
        }
        let blank = usize::from(area.height >= TALL);
        // the line over the text and the search have a row each
        let room = self.frame(area).rows().saturating_sub(1 + blank + LIST_MIN);
        let text = match self.view {
            View::Words(..) | View::Box(..) => {
                let (info, main) = self.page(th, self.cols(area));
                TEXT.max(info.len() + main.len() + self.said_lines(th, area).len())
            }
            _ => TEXT,
        };
        self.pick.below = (1 + text + feet.max(2)).min(room) as u16;
        self.pick.header = "\n".repeat(blank);
        self.pick.cursor = matches!(self.view, View::List);
        self.pick.keys = chrome::pairs(&help(th));
        let settings = |of: &[Node]| of.iter().filter(|n| matches!(n, Node::Setting(..) | Node::Part(..))).count();
        let all = self.all.len() + self.parts.len();
        self.pick.count = Some(match (self.pick.query.is_empty(), self.nodes.get(..=self.pick.sel)) {
            (true, _) => format!("{all} in all"),
            (false, Some(to)) => format!("{} of {}", settings(to), settings(&self.nodes)),
            (false, None) => format!("0 of {all}"),
        });
        self.pick.clamp(area);
        let (sel, rows) = (self.pick.sel, usize::from(pick::geo(area, &self.pick).list.height));
        if std::mem::take(&mut self.opened) {
            let depth = self.nodes[sel].depth();
            let inside = self.nodes[sel + 1..].iter().take_while(|n| n.depth() > depth).count();
            self.pick.top = self.pick.top.max((sel + 1 + inside).saturating_sub(rows).min(sel));
        }
        // the group of what was found shows with the first row under it
        if rows > 1 && self.pick.top == sel && sel > 0 && matches!(self.nodes[sel - 1], Node::Found(..)) {
            self.pick.top -= 1;
        }
    }

    /// The mark before a name: whether something is wrong there, and whether a value is changed.
    fn mark(&self, th: &Theme, wrong: bool, changed: bool) -> Span<'static> {
        let (text, colour) = match (wrong, changed) {
            (true, _) => ("!", th.needs),
            (_, true) => ("*", th.value),
            _ => (" ", th.value),
        };
        Span::styled(text, Style::new().fg(colour))
    }

    fn row(&self, th: &Theme, node: Node, chosen: bool, w: usize) -> Line<'static> {
        let (mark, name, now, colour) = match node {
            Node::Gap => return Line::default(),
            Node::Found(of, name) => {
                let name = if of.is_empty() { name.into() } else { format!("{of}: {name}") };
                return Line::styled(th.g.trunc(&name, w), chrome::heading(th));
            }
            Node::Group(g, depth) => {
                let holds = self.holds(g);
                let open = self.is_open(g, depth);
                let many = |is: &dyn Fn(&Entry) -> bool| {
                    holds
                        .iter()
                        .filter(|n| matches!(n, Node::Setting(i, _) if is(&self.all[*i])))
                        .count()
                };
                let parts = holds.iter().filter(|n| matches!(n, Node::Part(i, _) if is_wrong(&self.parts[*i])));
                // a closed group says what is in it
                let (fix, changes) = match open || is_own(g) {
                    true => (0, 0),
                    false => (parts.count() + many(&|e| self.wrong(e).is_some()), many(&changed)),
                };
                let mark = self.mark(th, fix > 0, changes > 0);
                let (says, colour) = match (fix, changes) {
                    (0, 0) => (String::new(), th.meta),
                    (0, n) => (format!("{n} changed"), th.meta),
                    (n, _) => (format!("{n} to fix"), th.needs),
                };
                let st = match chosen {
                    true => chrome::name(th, true),
                    false if g.name == PROBLEMS.name => chrome::heading(th).fg(th.needs),
                    false => chrome::heading(th),
                };
                let count = format!(" {}", holds.len());
                let name = format!(" {} {}", fold_mark(&th.g, open), g.name);
                let to = if says.is_empty() { w } else { 1 + name_cells(w) };
                let name = th.g.trunc(&name, to.saturating_sub(1 + 2 * depth + count.width()));
                let gap = to.saturating_sub(2 * depth + name.width() + count.width());
                return Line::from(vec![
                    Span::raw(" ".repeat(2 * depth)),
                    mark,
                    Span::styled(name, st),
                    Span::styled(count, Style::new().fg(th.meta)),
                    Span::styled(format!("{}{says}", " ".repeat(gap)), Style::new().fg(colour)),
                ]);
            }
            Node::Setting(i, _) => {
                let e = &self.all[i];
                let wrong = self.wrong(e).is_some();
                let colour = if wrong { th.needs } else { th.value };
                (self.mark(th, wrong, changed(e)), e.name.to_string(), e.now.clone(), colour)
            }
            Node::Part(i, _) => {
                let p = &self.parts[i];
                let colour = match p.state {
                    claude::State::Wrong => th.needs,
                    claude::State::Looking => th.meta,
                    claude::State::Fine => th.value,
                };
                (self.mark(th, is_wrong(p), false), p.name.clone(), p.now.clone(), colour)
            }
            Node::Stray(i, _) => (
                self.mark(th, true, false),
                self.wrong[i].option.clone(),
                "no setting".into(),
                th.needs,
            ),
        };
        // the value is second text, and has a colour only where something is wrong
        let (st, second) = match colour == th.value {
            true => (chrome::name(th, chosen), th.meta),
            false if chosen => (chrome::name(th, true), colour),
            false => (Style::new().fg(colour), colour),
        };
        let indent = 2 * node.depth();
        let of_name = name_cells(w);
        // the mark and a blank cell after it
        let w = w.saturating_sub(2);
        let room = of_name.saturating_sub(indent);
        // the last cell stays empty, so two long texts don't run together
        let most = room.saturating_sub(1);
        let name = match name.width() > most {
            true => th.g.trunc(&name.replacen(", account ", ", ", 1), most),
            false => name,
        };
        let name = cell(th, &name, room);
        // a value may be a path, a model or a command, and a check's is a sentence
        let now = match node {
            Node::Setting(..) => th.g.trunc_middle(&now, w - of_name),
            _ => th.g.trunc(&now, w - of_name),
        };
        Line::from(vec![
            Span::raw(" ".repeat(indent)),
            mark,
            Span::styled(format!(" {name}"), st),
            Span::styled(now, Style::new().fg(second)),
        ])
    }

    /// The buttons and their line over the footer, and where each is.
    fn feet(&self, th: &Theme, area: Rect) -> (Vec<Line<'static>>, Vec<(Rect, usize)>) {
        let at = self.part(area);
        let (w, rows) = (usize::from(at.width), usize::from(at.height));
        // only the rows that the text leaves
        let free = if !self.view.with_list() {
            let (info, main) = self.page(th, w);
            rows.saturating_sub(1 + info.len() + main.len() + usize::from(!main.is_empty()))
        } else if self.pick.beside {
            rows.saturating_sub(1 + 2 * TEXT)
        } else {
            usize::from(area.height).saturating_sub(LIST_ROOM)
        };
        let place = |all: &[Button<Act>], lit, row| buttons::place(th, all, lit, row, buttons::TEXT, buttons::TEXT + free);
        let own = self.buttons();
        let row = buttons::measure(th, &own, w, self.tablet);
        let (mut lines, mut places) = place(&own, self.lit(), &row);
        if self.view.read_first() {
            // the text has the same rows with each button there and lit, so none hides a row that was read
            let all = self.every_button();
            let row = buttons::measure(th, &all, w, self.tablet);
            let most = (0..all.len()).map(|lit| place(&all, lit, &row).0.len()).max().unwrap_or(0);
            let over = most.saturating_sub(lines.len());
            lines.splice(0..0, vec![Line::default(); over]);
            places.iter_mut().for_each(|(r, _)| r.y += over as u16);
        }
        let y = at.bottom().saturating_sub(lines.len() as u16);
        places.iter_mut().for_each(|(r, _)| (r.x, r.y) = (r.x + at.x, r.y + y));
        (lines, places)
    }

    /// The place of the text in the part with the list, over `feet` rows of buttons.
    fn text_at(&self, area: Rect, feet: usize) -> Rect {
        let part = self.part(area);
        Rect {
            y: part.y + 1,
            height: part.height.saturating_sub(1 + feet as u16),
            ..part
        }
    }

    /// The text of an open view, and under it the lines that have to stay in sight.
    fn page(&self, th: &Theme, w: usize) -> (Vec<Line<'static>>, Vec<Line<'static>>) {
        let (value, meta) = (Style::new().fg(th.value), Style::new().fg(th.meta));
        let e = self.entry();
        let mut info = match &self.view {
            View::All(_) | View::Import(..) => vec![],
            View::More => many("For all settings. Each one lists what it does before it does it.", w, "", value),
            View::Export(out, ..) => {
                let mut lines = out.lines.clone();
                if lines.is_empty() {
                    lines.push("No setting is changed, so there is nothing to export.".into());
                }
                let of = |all: &[String], st| all.iter().flat_map(|l| many(l, w, "", st)).collect::<Vec<_>>();
                let mut all = of(&lines, value);
                all.extend(of(&out.left, meta));
                all
            }
            View::Runs(offer) => {
                let mut all = vec![];
                for (s, v) in offer.changes.iter().filter(|c| carry::runs(c)) {
                    let was = carry::old(s, &self.saw);
                    all.extend(many(
                        &format!("The file has a command for {}, which cockpit runs. Now: {was}", s.name),
                        w,
                        "",
                        meta,
                    ));
                    all.extend(whole(v, w, value));
                }
                all
            }
            View::Changes(offer) => {
                let mut all = vec![];
                if offer.changes.is_empty() {
                    all.extend(many("There is no change to import.", w, "", value));
                }
                for (s, v) in &offer.changes {
                    let line = format!("{}: {} to {}", s.name, carry::old(s, &self.saw), s.shown(v));
                    all.extend(many(&line, w, "", value));
                }
                for why in &offer.left {
                    all.extend(many(&format!("left out: {why}"), w, "", meta));
                }
                all
            }
            View::Answer(said) => answer(th, said, w),
            View::Repair(p) => {
                let mut out: Vec<_> = p.notes.iter().flat_map(|n| many(n, w, "", value)).collect();
                out.push(Line::default());
                for l in &p.diff {
                    let st = match l.as_bytes().first() {
                        Some(b'+') => Style::new().fg(th.done),
                        Some(b'-') => Style::new().fg(th.needs),
                        _ => meta,
                    };
                    out.extend(many(l, w, "", st));
                }
                out
            }
            View::Command(_, text, _) if text.is_empty() => {
                let now = e.map_or("", |e| &e.now);
                many(
                    &format!("Nothing is typed, so this takes the command out. Now: {now}"),
                    w,
                    "",
                    value,
                )
            }
            View::Command(_, text, _) => whole(text, w, value),
            _ => self.about(th, w),
        };
        let mut main = vec![];
        match &self.view {
            View::Both(s) => {
                if let Some(e) = e
                    && let Some(conf) = &e.hides
                {
                    main.extend(many(&format!("Now        {}, from this screen", e.now), w, "", value));
                    let not = "not used while this screen has a value";
                    main.extend(many(&format!("tmux.conf  {conf}, {not}"), w, "", Style::new().fg(th.error)));
                    main.extend(many(&format!("Default    {}", s.shown(s.default)), w, "", value));
                }
            }
            View::Words(s, at) => {
                for (i, (word, means)) in s.allowed.words().iter().enumerate() {
                    let now = e.is_some_and(|e| e.raw.as_deref() == Some(*word)).then_some("now");
                    let default = (s.default == *word).then_some("the default");
                    let notes: Vec<&str> = [*means].into_iter().filter(|m| !m.is_empty()).chain(now).chain(default).collect();
                    main.push(Line::from(vec![
                        chrome::lit(th, i == *at),
                        Span::styled(format!(" {word:<9}"), chrome::name(th, i == *at)),
                        Span::styled(th.g.trunc(&notes.join(", "), w.saturating_sub(2 + word.width().max(9))), meta),
                    ]));
                }
            }
            View::Box(_, text, cur, _) => {
                if e.is_some_and(|e| e.raw.is_none()) {
                    info.extend(many("A part of the value now is hidden, so the box starts empty.", w, "", meta));
                }
                main.extend(typed_new(th, text, *cur, w).0);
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
            View::Export(_, text, cur) | View::Import(text, cur) => {
                main.extend(many("File", w, "", meta));
                main.extend(typed(&th.g, text, *cur, w, value, cursor_style(th)).0);
            }
            View::List | View::Whole | View::Answer(_) | View::Command(..) => {}
            View::More | View::Runs(_) | View::Changes(_) | View::Repair(_) => {}
        }
        (info, main)
    }

    /// How many of the page's text lines there are, and the rows they have.
    fn page_room(&self, th: &Theme, area: Rect) -> (usize, usize) {
        let (info, main) = self.page(th, self.cols(area));
        let gap = usize::from(!main.is_empty() && !self.view.with_list());
        let taken = main.len() + gap + self.said_lines(th, area).len();
        let rows = self.rows(area, self.feet(th, area).0.len());
        (info.len(), rows.saturating_sub(taken))
    }

    /// The rows of the view's text, over `feet` rows of buttons.
    fn rows(&self, area: Rect, feet: usize) -> usize {
        match self.view.with_list() {
            true => usize::from(self.text_at(area, feet).height),
            // a blank line over the buttons
            false => self.frame(area).rows().saturating_sub(1 + feet),
        }
    }

    fn said_lines(&self, th: &Theme, area: Rect) -> Vec<Line<'static>> {
        let w = self.cols(area);
        self.said.as_ref().map_or_else(Vec::new, |said| answer(th, said, w))
    }

    /// The text of the chosen row. What a change did stands in for it, as both may not fit.
    fn list_text(&self, th: &Theme, area: Rect) -> Vec<Line<'static>> {
        let said = self.said_lines(th, area);
        if said.is_empty() { self.about(th, self.cols(area)) } else { said }
    }

    /// Scrolls a text of `n` lines in `room` rows. One that fits stays.
    fn scroll(&mut self, c: KeyCode, n: usize, room: usize) {
        if let Some(top) = chrome::scroll(c, self.top, last_top(n, room), room) {
            self.top = top;
        }
    }

    /// Opens what a button said when it is cut under the list.
    fn open_answer(&mut self, th: &Theme, area: Rect) -> bool {
        let room = self.text_at(area, self.feet(th, area).0.len()).height;
        let is_cut = matches!(self.view, View::List) && self.said_lines(th, area).len() > usize::from(room);
        if let Some(said) = self.said.take_if(|_| is_cut) {
            self.show(View::Answer(said));
        }
        is_cut
    }

    fn render(&self, f: &mut Frame, th: &Theme) -> chrome::Drawn {
        let area = f.area();
        // a long name has a short word here, so that a phone's line keeps esc: the lit button says the rest
        let lit = self.buttons().get(self.lit()).map(|b| match b.name {
            "Use the default" | "Use the right name" => "use it".into(),
            "Show the change" => "show it".into(),
            name => name.to_lowercase(),
        });
        let mut hints = vec![];
        if let Some(does) = &lit {
            hints.push(("Enter", does.as_str()));
        }
        hints.push((th.g.key_tab, "next button"));
        // the other views have a button that goes back
        let list = matches!(self.view, View::List);
        let ends: &[_] = if list {
            &[("F1", "keys"), ("esc", "close")]
        } else {
            &[("esc", "back")]
        };
        hints.extend(ends);
        let chips = if self.tablet && list { ends } else { &[] };
        let hints = chrome::pairs(if self.tablet { &[] } else { &hints });
        let row = |i: usize, chosen: bool, w: usize| self.nodes.get(i).map_or_else(Line::default, |n| self.row(th, *n, chosen, w));
        let look = Look {
            hints: Some(hints.clone()),
            row: Some(&row),
            ..Look::default()
        };
        // the card for a small window and the help take the whole area
        if pick::too_small(area) || self.pick.help.is_some() {
            return pick::render_with(f, area, &self.pick, th, &look);
        }
        let w = self.cols(area);
        let at = self.part(area);
        let bold = Style::new().fg(th.accent).add_modifier(Modifier::BOLD);
        let (feet, _) = self.feet(th, area);
        let feet_at = Rect {
            y: at.bottom().saturating_sub(feet.len() as u16),
            height: feet.len() as u16,
            ..at
        };
        let said = self.said_lines(th, area);
        let (name, fact) = match &self.view {
            View::List => (String::new(), ""),
            View::All(_) => ("Reset all".into(), "what would change"),
            View::Answer(_) => ("What it did".into(), ""),
            View::More => ("More".into(), ""),
            View::Export(..) => ("Export".into(), "what goes into the file"),
            View::Import(..) => ("Import".into(), "from which file"),
            View::Runs(_) => ("Import".into(), "a command"),
            View::Changes(_) => ("Import".into(), "what would change"),
            View::Repair(p) => (p.part.name.clone(), "what would change"),
            _ => (self.held().map_or_else(|| self.place(self.pick.sel).1, |s| s.name.into()), ""),
        };
        let mut drawn;
        let body;
        if self.view.with_list() {
            drawn = pick::render_with(f, area, &self.pick, th, &look);
            let g = pick::geo(area, &self.pick);
            let more = self.pick.shown.len().saturating_sub(self.pick.top + usize::from(g.list.height));
            // beside the list the line is not under its last row, which has one of its own then
            f.render_widget(self.rule(th, w, if self.pick.beside { 0 } else { more }), g.part);
            if let Some(at) = g.under.filter(|_| more > 0) {
                let below = below(more);
                let line =
                    th.g.round
                        .horizontal_top
                        .repeat(usize::from(at.width).saturating_sub(below.width()));
                let (faint, meta) = (Style::new().fg(th.faint), Style::new().fg(th.meta));
                f.render_widget(Line::from(vec![Span::styled(line, faint), Span::styled(below, meta)]), at);
            }
            body = self.text_at(area, feet.len());
        } else {
            let shell = chrome::Shell {
                title: Some((&name, chrome::Fact::Name(fact))),
                hints,
                count: String::new(),
            };
            drawn = shell.draw(f, area, th);
            body = Rect {
                height: at.height.saturating_sub(feet.len() as u16),
                ..at
            };
        }
        if matches!(self.view, View::List) {
            let text = self.list_text(th, area);
            let room = usize::from(body.height);
            let top = self.top.min(last_top(text.len(), room));
            let is_cut = text.len() - top > room;
            let mut lines = cut(th, text, top, room);
            if let Some(last) = lines.last_mut().filter(|_| is_cut) {
                last.spans.push(Span::styled(format!(" {}", th.g.key_right), bold));
            }
            f.render_widget(Paragraph::new(lines), body);
        } else {
            let (info, mut main) = self.page(th, w);
            let (_, room) = self.page_room(th, area);
            // a text or a list of words longer than its room is shown up to the line of the cursor
            let line = match &self.view {
                View::Words(_, at) => *at,
                View::Box(_, text, cur, _) => typed_new(th, text, *cur, w).1,
                view => view
                    .typed()
                    .map_or(0, |(text, cur)| typed(&th.g, text, cur, w, Style::new(), Style::new()).1),
            };
            let most = self.rows(area, feet.len()).saturating_sub(said.len()).max(1);
            let skipped = (line + 1).saturating_sub(most);
            main = main.into_iter().skip(skipped).take(most).collect();
            let mut lines = cut(th, info, self.top, room);
            if !main.is_empty() && !self.view.with_list() {
                lines.push(Line::default());
            }
            let (first, words) = (lines.len(), main.len());
            lines.extend(main);
            lines.extend(said);
            f.render_widget(Paragraph::new(lines), body);
            if matches!(self.view, View::Words(..)) {
                // their numbers come after those of the list's rows, which take no tap here
                for (i, row) in body.rows().skip(first).take(words).enumerate() {
                    drawn.add(row, Hit::Row(self.nodes.len() + skipped + i));
                }
            }
        }
        f.render_widget(Paragraph::new(feet), feet_at);
        drawn.chips(f, chrome::room(area).keys, th, chips);
        drawn
    }

    /// Whether the key closes the screen.
    fn key(&mut self, th: &Theme, k: KeyEvent, area: Rect) -> bool {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && k.code == KeyCode::Char('c') {
            return true;
        }
        if pick::too_small(area) || self.pick.help.is_some() {
            return self.pick.key(k, area) == Outcome::Cancel;
        }
        if k.code == KeyCode::Right && self.open_answer(th, area) {
            return false;
        }
        self.said = None;
        if !(matches!(k.code, KeyCode::Left | KeyCode::Right) && self.has_arrows())
            && let Some(lit) = buttons::moved(k.code, self.lit(), self.buttons().len().max(1))
        {
            self.light(lit);
            return false;
        }
        if k.code == KeyCode::Enter {
            self.press();
            return false;
        }
        if matches!(self.view, View::List) {
            return self.list_key(k, area);
        }
        if k.code == KeyCode::Esc || (k.code == KeyCode::Left && matches!(self.view, View::Whole | View::Answer(_))) {
            self.back();
            return false;
        }
        let (n, room) = self.page_room(th, area);
        match (&mut self.view, k.code) {
            (View::Words(_, at), KeyCode::Up) => *at = at.saturating_sub(1),
            (View::Words(s, at), KeyCode::Down) => *at = (*at + 1).min(s.allowed.words().len().saturating_sub(1)),
            (view, c) => {
                if !matches!(c, KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown)
                    && let Some((text, cur)) = view.typed_mut()
                {
                    edit(text, cur, k, ctrl, false);
                    // an Enter after it is meant for the text
                    self.light = None;
                    return false;
                }
                self.scroll(c, n, room);
            }
        }
        false
    }

    /// Whether the tap closes the screen. `drawn` is what the last frame showed.
    fn mouse(&mut self, th: &Theme, m: MouseEvent, area: Rect, now: u64, drawn: &chrome::Drawn) -> bool {
        let on = drawn.at(&m);
        if let Some(Hit::Key(k)) = on {
            return self.wait.press(now, true) && self.key(th, k, area);
        }
        let tap = matches!(m.kind, MouseEventKind::Down(MouseButton::Left));
        // no key has to be there in tablet mode: the help and the small card close with a tap too
        if pick::too_small(area) {
            return tap && self.tablet;
        }
        if self.pick.help.is_some() {
            if tap && self.wait.press(now, true) {
                self.pick.help = None;
            }
            return false;
        }
        if tap {
            let hit = |r: &Rect| r.contains((m.column, m.row).into());
            let button = self.feet(th, area).1.iter().find(|(r, _)| hit(r)).map(|(_, i)| *i);
            if !self.wait.press(now, button.is_some()) {
                return false;
            }
            if let Some(i) = button {
                self.said = None;
                let was = self.lit();
                self.light(i);
                let makes = self.buttons().get(i).is_some_and(|b| matches!(b.act, Act::Make(_)));
                if was != i && makes && self.view.asks() {
                    // what it does is read first
                    return false;
                }
                self.press();
                return false;
            }
            let text_at = self.text_at(area, self.feet(th, area).0.len());
            if hit(&text_at) && self.open_answer(th, area) {
                return false;
            }
            let said = self.said.take().is_some();
            let lines = self.about(th, self.cols(area)).len();
            if matches!(self.view, View::List) && !said && hit(&text_at) && lines > usize::from(text_at.height) {
                self.show(View::Whole);
                return false;
            }
        }
        let wheel = match m.kind {
            MouseEventKind::ScrollUp => Some(KeyCode::PageUp),
            MouseEventKind::ScrollDown => Some(KeyCode::PageDown),
            _ => None,
        };
        // with two halves the wheel scrolls the one it is over
        let on_text = self.part(area).contains((m.column, m.row).into());
        let halves = self.pick.beside && self.view.with_list();
        if let (Some(c), View::List, true) = (wheel, &self.view, halves && on_text) {
            let room = self.text_at(area, self.feet(th, area).0.len()).height;
            self.scroll(c, self.list_text(th, area).len(), usize::from(room));
        } else if matches!(self.view, View::List) {
            self.list_mouse(m, area, on);
        } else if tap {
            let word = |i: usize| i.checked_sub(self.nodes.len());
            if let (View::Words(_, at), Some(Hit::Row(i))) = (&mut self.view, on) {
                *at = word(i).unwrap_or(*at);
            }
        } else if let Some(c) = wheel.filter(|_| !halves || on_text) {
            self.key(th, KeyEvent::from(c), area);
        }
        false
    }

    fn list_mouse(&mut self, m: MouseEvent, area: Rect, on: Option<Hit>) {
        let was = self.pick.sel;
        let tapped = on.is_some();
        let again = match on {
            Some(Hit::Row(i)) => self.pick.tap(i),
            _ => {
                self.pick.wheel(m, area);
                false
            }
        };
        match self.chosen() {
            Some(n) if n.only_read() && tapped => self.pick.sel = was,
            Some(Node::Group(g, depth)) if tapped => self.turn(g, depth),
            // a second tap opens the row, and never presses a button that sets a value
            Some(_) if again => {
                let e = self.entry();
                let change = e.and_then(|e| Some((e, e.setting.filter(|s| s.change != Change::Never)?)));
                self.show(change.map_or(View::Whole, |(e, s)| self.change(e, s)));
            }
            _ => self.step_off(was),
        }
    }

    fn paste(&mut self, text: &str) {
        if let Some((to, cur)) = self.view.typed_mut() {
            self.said = None;
            put(to, cur, &pasted(text, false));
            self.light = None;
        }
    }
}

fn more() -> Button<Act> {
    button(Act::Show(View::More), "More", "Export, import and reset all.".into())
}

/// The file that the boxes start with.
const FILE: &str = "~/cockpit-settings.json";

/// The file that `name` means. The screen has no folder that the user sees, so it is a full path.
fn path(name: &str) -> Result<PathBuf, String> {
    let home = std::env::var("HOME").ok().filter(|h| h.starts_with('/'));
    match (name.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => Ok(PathBuf::from(home).join(rest)),
        _ if name.starts_with('/') => Ok(name.into()),
        _ => Err(format!("give the whole path, as {FILE}")),
    }
}

/// `name`, or with a number in it when a file has that name. A folder is no file.
fn free(name: &str) -> String {
    let taken = |n: &str| path(n).is_ok_and(|p| std::fs::symlink_metadata(p).is_ok());
    let folder = path(name).is_ok_and(|p| p.is_dir());
    let (stem, end) = name.strip_suffix(".json").map_or((name, ""), |s| (s, ".json"));
    let mut others = (2..100).map(|n| format!("{stem}-{n}{end}"));
    if folder || !taken(name) { None } else { others.find(|n| !taken(n)) }.unwrap_or_else(|| name.into())
}

fn help(th: &Theme) -> Vec<(&'static str, &'static str)> {
    vec![
        ("any key", "adds to the search"),
        ("⌫  ^U", "delete a letter, clear the search"),
        (th.g.key_updown, "one row"),
        ("PgUp PgDn", "a page"),
        ("Home End", "the first, the last"),
        (th.g.key_right, "open a group, go into it, or read all about a setting"),
        (th.g.key_left, "close a group, go to the one around it, or go back"),
        (th.g.key_tab, "the next button"),
        ("Enter", "does what the lit button says"),
        ("click", "choose a row, open or close a group"),
        ("wheel", "scroll"),
        ("click again", "change the setting, or read all about it"),
        ("esc", "back, or close"),
        ("*", "stands before a setting you changed"),
        ("!", "stands before one with a problem"),
    ]
}

fn is_wrong(p: &Part) -> bool {
    p.state == claude::State::Wrong
}

/// The button that puts `f` right, and what it does.
fn fix(f: &Found) -> Option<Button<Act>> {
    let line = |s: &Setting, v: &str| format!("Sets {} to {}. The others stay.", s.name, s.shown(v));
    match f.fix {
        Fix::Default(s) => {
            let make = Act::Make(Do::Set(s.option, s.default.into()));
            Some(button(make, "Use the default", line(s, s.default)))
        }
        Fix::Meant(s) if s.change == Change::AfterShowing => {
            let show = Act::Show(View::Command(s, f.now.clone(), Some(f.option.clone())));
            let what = format!("Shows the whole command before {} takes it.", s.name);
            Some(button(show, "Use the right name", what))
        }
        Fix::Meant(s) => {
            let make = Act::Make(Do::Meant(f.option.clone(), s.option, f.now.clone()));
            Some(button(make, "Use the right name", line(s, &f.now)))
        }
        Fix::None => None,
    }
}

/// What a button said, in the colour of a change made or of one that failed.
fn answer(th: &Theme, said: &Result<String, String>, w: usize) -> Vec<Line<'static>> {
    match said {
        Ok(t) => many(t, w, "", Style::new().fg(th.done)),
        Err(t) => many(t, w, "", Style::new().fg(th.needs)),
    }
}

/// The box for a new value, in lines of `w`, and the line of its cursor.
fn typed_new(th: &Theme, text: &str, cur: usize, w: usize) -> (Vec<Line<'static>>, usize) {
    let (lines, at) = typed(
        &th.g,
        text,
        cur,
        w.saturating_sub(FACT),
        Style::new().fg(th.value),
        cursor_style(th),
    );
    (named(th, "New value", lines), at)
}

/// A command as it runs, with a character that would not show as its code.
fn whole(text: &str, w: usize, st: Style) -> Vec<Line<'static>> {
    many(&crate::layout::restore::escaped(text), w, "", st)
}

/// How many rows of the list are below its last one, in words.
fn below(more: usize) -> String {
    if more == 0 { String::new() } else { format!(" {more} more below") }
}

/// The last line that a text of `n` lines may begin at in `room` rows: with one row less, as [`cut`] takes one.
fn last_top(n: usize, room: usize) -> usize {
    if n > room { n - room.saturating_sub(1) } else { 0 }
}

/// `text` from its line `top` on in `room` rows, the last one saying how much is left.
fn cut(th: &Theme, text: Vec<Line<'static>>, top: usize, room: usize) -> Vec<Line<'static>> {
    let left = text.len().saturating_sub(top);
    if left <= room || room == 0 {
        return text.into_iter().skip(top).take(room).collect();
    }
    let mut out: Vec<Line<'static>> = text.into_iter().skip(top).take(room - 1).collect();
    out.push(chrome::more(th, left - (room - 1)));
    out
}

fn read() -> Result<(Vec<Entry>, Vec<Found>, saved::Saw), String> {
    let now = crate::data::every_global()?;
    let mut wrong = super::wrong(&now, "the share used");
    // what stops the hooks comes first
    wrong.sort_by_key(|f| !f.fails);
    let saw = saved::saw(now);
    Ok((super::entries(&saw)?, wrong, saw))
}

pub(super) fn main() -> i32 {
    let mode = std::env::var("COCKPIT_PANEL_MODE").ok();
    let made = crate::panel::tablet_mode(mode.as_deref(), crate::panel::is_termux())
        .and_then(|tablet| read().map(|(all, wrong, saw)| Screen::new(all, wrong, saw, tablet)));
    let mut s = match made {
        Ok(s) => s,
        Err(why) => {
            crate::out::err_line(format_args!("cockpit-tui: {why}"));
            return 1;
        }
    };
    if crate::backend::open_input(|| crate::backend::restore(crate::backend::Screen::Stdout, true)).is_err() {
        crate::out::err_line("cockpit-tui: settings: no usable terminal");
        return 1;
    }
    let th = Theme::load();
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
        s.take_look();
        if let Some(todo) = &s.todo {
            let what = match todo {
                Do::Preview(..) => "Looking what would change",
                Do::Repair => "Repairing",
                _ => "Saving",
            };
            s.said = Some(Ok(format!("{what}{}", th.g.ellipsis)));
        }
        s.fit(&th, area);
        s.forget_row();
        let mut drawn = chrome::Drawn::default();
        if term.draw(|f| drawn = s.render(f, &th)).is_err() {
            break 1;
        }
        s.wait.frame(s.shown(), ms(), TAP_GUARD_MS);
        s.wait.list(drawn.list, ms());
        if leaving && s.wait.over() {
            break 0;
        }
        if s.todo.is_some() {
            s.run();
            // a key typed meanwhile was meant for the screen before
            crate::backend::flush_input();
            continue;
        }
        let look = (s.look.is_some() || !s.again.is_empty()).then_some(LOOK_MS);
        if let Some(wait) = s.wait.looks_for(ms()).into_iter().chain(look).min() {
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
        let closes = match crate::backend::read() {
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
                if !enter && s.view.typed().is_some() && matches!(k.code, KeyCode::Char(_)) {
                    s.wait.typed(s.shown());
                }
                closes
            }
            Ok(Event::Mouse(m)) if !leaving => s.mouse(&th, m, area, ms(), &drawn),
            Ok(Event::Paste(text)) if !leaving => {
                s.paste(&text);
                if s.view.typed().is_some() {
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
