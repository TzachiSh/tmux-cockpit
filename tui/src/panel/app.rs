//! The panel's state machine: views, keys, and the request round trip. No
//! terminal here, so every transition is a unit test away.
use super::action::{Hidden, held, sanitize, sent, under, under_box};
use super::again::{About, Again};
use super::agents::Agents;
use super::boxes::Boxes;
use super::capture::{Capture, REPO_BUDGET, Repo, SSH_LIKE, Session, is_local, is_shell, session_state, toplevel, window_kind};
use super::commands::{self, Row, Runs};
use super::envelope::{ChangesPart, Envelope, Flow, OutType, Part, RefItem, Role, Turn, build_refs, parts, redact_screen, ref_items};
use super::fill::{Fill, Here};
use super::history::{self, Wrote};
use super::last::{Last, Size};
use super::look::Looks;
use super::parse::{self, Opt, Query, Reply, Step};
use super::project::{self, Project};
use super::prompts::{self, Ctx};
use super::request::{Call, Effort, Fail, Now, Profile, Request, read_dir_ok};
use super::reuse::{self, Reuse, spaced};
use super::route::{Route, for_reuse, route};
use super::saved::{self, Doomed, Item, Key, List};
use super::shelf;
use super::stream::Events;
use super::template::{Act, Form, Id, Owner};
use super::unfinished::Unfinished;
use super::view::{Came, TABLET_MIN_H, TABLET_MIN_W};
use super::words::{self, Picks};
use crate::board::{Waiting, read_small, same_talk};
use crate::buttons::{self, Button, TAP_GUARD_MS, Wait};
use crate::data::Pane;
use crate::data::agentid::claude_cmd;
use crate::data::gitsafe::git_entry_above;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind};
use ratatui::layout::Rect;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

/// The limit of the call for "Reuse it" (#3124).
pub(crate) const REUSE_TIMEOUT: Duration = Duration::from_secs(60);
pub const MODELS: [&str; 4] = ["auto", "haiku", "sonnet", "opus"];

/// `@cockpit_panel_model`'s value `v` as an index of [`MODELS`], None for one the panel refuses.
pub fn first_model(v: &str) -> Option<usize> {
    if v.is_empty() {
        Some(0)
    } else {
        MODELS.iter().position(|m| *m == v)
    }
}

/// A kind of text a write can make, in the words the panel uses for it.
#[derive(Clone, Copy)]
pub struct Kind {
    pub out: OutType,
    /// Its row in the list of kinds.
    pub name: &'static str,
    pub note: &'static str,
    /// What comes after "Write".
    pub what: &'static str,
    /// The button that writes it.
    pub verb: &'static str,
}

const fn kind(out: OutType, name: &'static str, note: &'static str, what: &'static str, verb: &'static str) -> Kind {
    Kind {
        out,
        name,
        note,
        what,
        verb,
    }
}

pub const KINDS: [Kind; 4] = [
    kind(
        OutType::Prompt,
        "A prompt for Claude",
        "a task for Claude Code",
        "a prompt",
        "Write prompt",
    ),
    kind(
        OutType::Command,
        "A shell command",
        "one command to run in a terminal",
        "a shell command",
        "Write command",
    ),
    kind(
        OutType::Text,
        "A message",
        "text for a person: a reply, a note, an answer",
        "a message",
        "Write message",
    ),
    kind(
        OutType::Auto,
        "Let Claude pick",
        "the kind that fits your words and this screen",
        "a text",
        "Write it",
    ),
];

/// What a write makes in this window until another kind is picked.
fn usual(cap: &Capture) -> OutType {
    match window_kind(&cap.cmd, cap.agent.is_some()) {
        "claude" => OutType::Prompt,
        "shell" => OutType::Command,
        _ => OutType::Auto,
    }
}
pub const MAX_DRAFT: usize = 8000;
/// "Edit it here" on an answer prefills at most this many characters, the `…` included, cut
/// on whole graphemes (#365 child 5): a quarter of the draft, so the user has
/// room to make it an instruction.
pub const PREFILL_MAX: usize = 2000;
/// Past this the Compose head counts the draft against MAX_DRAFT.
pub const DRAFT_COUNT: usize = 6000;
/// Termux is said to cut an OSC string near 8 KB (unconfirmed): warned, not refused.
pub const COPY_TERMUX: usize = 6_000;
/// A resumed panel's first view: the close, the paste and the reopen fit inside
/// a slow double tap, and the reopened Steps put a button under the same finger.
pub const RESUME_GUARD_MS: u64 = 800;
/// An explore-first write's caps (#416), and a local Explain's at medium effort (#1647,
/// #1666): the prompt and a few reads on sonnet fit, and more reading than that is the
/// agent's task, so the call ends rather than keeps the user.
pub const EXPLORE_BUDGET_USD: f64 = 0.15;
pub const EXPLORE_TIMEOUT: Duration = Duration::from_secs(90);
/// A local Explain's caps at high effort and up (#1666): the owner's caps for one ask (D7),
/// the largest any panel call that reads has. A higher effort thinks more per read, and
/// reading more is why it is picked.
pub const EXPLAIN_DEEP_BUDGET_USD: f64 = 0.50;
pub const EXPLAIN_DEEP_TIMEOUT: Duration = Duration::from_secs(300);

/// What a local Explain may spend reading the pane's folder at effort `e`, or None for
/// the text call with the plain prompt (#1666). The effort alone decides: which question
/// was asked, a quick one or typed words, does not.
fn explain_caps(e: Effort) -> Option<(f64, Duration)> {
    match e {
        Effort::Low => None,
        Effort::Medium => Some((EXPLORE_BUDGET_USD, EXPLORE_TIMEOUT)),
        Effort::High | Effort::XHigh | Effort::Max => Some((EXPLAIN_DEEP_BUDGET_USD, EXPLAIN_DEEP_TIMEOUT)),
    }
}
const ROUNDS_WRITE: usize = 3;
const ROUNDS_EXPLAIN: usize = 6;
const BEST_GUESS: &str = "(no preference - use your best guess and state the assumption)";
/// The one retry a write gets when it asks with no questions left: still no
/// guess at what only the user knows (#503). It can go out in the turn of [`BEST_GUESS`], so it
/// leaves the points of that answer to the prompt's own rule for them (#515).
pub(super) const WRITE_NOW: &str = concat!(
    "(no questions left: write it now. A point I left to your best guess follows your rule for that. ",
    "For anything else that only I know, do not guess: have Claude Code ",
    "come back to me with the options for it first, or leave a placeholder for it)"
);

pub const QUICK: [(&str, &str); 4] = [
    ("What is it doing?", "What is happening here right now?"),
    ("What should happen next?", "What should happen next, and what do I type or tap?"),
    ("Is something wrong?", "Is something wrong here? How do I fix it?"),
    (
        "Explain everything",
        "(no question) What is on this screen and what should I do next?",
    ),
];

/// The row under them, for a question of the person's own.
pub const OWN_WORDS: &str = "In your own words";

/// The next panel opens on a kept file that is still there (#3008), so one that is done goes.
fn drop_state(f: &Path) {
    if let Err(e) = std::fs::remove_file(f) {
        crate::out::err_line(format_args!("cockpit-tui: cannot delete {}: {e}", f.display()));
    }
}

/// A folder as a note draws it: control characters out (a kept one is a file's text), on
/// one line, cut at 200 characters, `?` for none, as cockpit-panel writes it.
fn shown_dir(d: &str) -> String {
    let d: String = sanitize(d).replace('\n', " ").chars().take(200).collect();
    if d.is_empty() { "?".into() } else { d }
}

/// Programs that take a bracketed paste as one block, with [`claude_cmd`]'s and [`SSH_LIKE`]: the
/// remote shell gets it. Anywhere else each line of a paste may run alone.
const BRACKETED_OK: [&str; 7] = ["bash", "zsh", "fish", "node", "tmux", "vim", "nvim"];

/// The left button went down on the text and is not up yet.
pub struct Drag {
    /// The screen at the press.
    screen: Seen,
    /// Where its text was then.
    on: Rect,
    /// What a click there does, unless the press came too soon after the screen did.
    tap: Option<Tap>,
    /// The column and the row of the press.
    from: (u16, u16),
    /// The row it is on now, once it is a drag and no click that slipped.
    to: Option<u16>,
    /// The marked rows, as the last frame drew them.
    text: String,
    /// It began in the box, on the letter at this offset, and marks letters. The cursor stays there until
    /// the release: it takes a cell, so letters would move under the mouse.
    letter: Option<usize>,
    /// It went further than a click that slipped by one column, so its end copies.
    far: bool,
}

/// A box that takes text, as the last frame drew it.
#[derive(Clone, Copy, Debug)]
pub struct BoxAt {
    /// Which of the screen's boxes it is.
    pub i: usize,
    pub on: Rect,
    /// The first of its rows on the screen.
    pub first: usize,
    /// Whether the window can show more of its rows above and below.
    pub above: bool,
    pub below: bool,
}

/// What a tap on a recorded hit rect does: the key the element stands for, or
/// an entry chosen by its index (`Pick` also presses Enter on it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tap {
    Key(KeyEvent),
    /// A button of the row, by its place.
    Button(usize),
    Pick(usize),
    Select(usize),
    /// An entry that is cut off at the window's edge: it is selected and shown whole, no more.
    Show(usize),
    /// A word of the row of the pane's last lines.
    Last(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InputKind {
    Other,
    Explain,
    FollowUp,
    /// What should change in the text or the steps under it (#3123).
    Change,
}

/// What `^U` cleared in one box, for its `^Z`, each with the kind picked for it. The last is the newest.
pub type Cleared = Vec<(String, OutType)>;

/// The words of a one-line box that was left, and the question they answer, if they answer one.
#[derive(Clone, Debug, PartialEq)]
pub struct Aside {
    pub kind: InputKind,
    pub about: String,
    pub text: String,
}

/// A conversation that the panel went on from (#3238), and the words left in its boxes.
#[derive(Clone, Debug, PartialEq)]
pub struct Past {
    pub run: Run,
    pub asides: Vec<Aside>,
}

impl Past {
    /// A `run` that is over is the last answer when it has one, with the words left in its boxes. Returns the
    /// words of an older one, which has no box any more.
    pub fn renew(past: &mut Option<Self>, run: Option<Run>, asides: &mut Vec<Aside>) -> Vec<Aside> {
        let Some(run) = run.filter(|r| r.flow.is_qa() && r.answered()) else {
            return vec![];
        };
        let asides = asides.extract_if(.., |a| a.kind != InputKind::Explain).collect();
        past.replace(Self { run, asides }).map_or(vec![], |old| old.asides)
    }
}

/// The last press of a mouse button in the panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Press {
    None,
    Down,
    /// Released at this time, or the first key while it was down came then: a release that got lost
    /// holds nothing for long.
    Up(u64),
}

impl Press {
    pub fn after(self, e: &Event, ms: u64) -> Self {
        match e {
            Event::Mouse(m) if matches!(m.kind, MouseEventKind::Down(_)) => Self::Down,
            Event::Mouse(m) if matches!(m.kind, MouseEventKind::Up(_)) => Self::Up(ms),
            Event::Key(_) | Event::Paste(_) if self == Self::Down => Self::Up(ms),
            _ => self,
        }
    }

    /// Until when a second press of a double click can come.
    pub fn again_until(self) -> Option<u64> {
        match self {
            Self::Up(at) => Some(at + TAP_GUARD_MS),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum View {
    Compose,
    /// Tab from Compose (#3108): [`App::kinds`], one a row.
    Kinds {
        sel: usize,
    },
    Busy,
    Question {
        sel: usize,
        /// `None` follows the selection; PgUp lets the question's start be read.
        scroll: Option<usize>,
    },
    Input {
        kind: InputKind,
        text: String,
        /// The cursor: a byte offset into `text`, on a char boundary.
        cur: usize,
        back: Box<View>,
    },
    Result {
        label: String,
        text: String,
        scroll: usize,
    },
    Steps {
        label: String,
        items: Vec<Step>,
        sel: usize,
        /// One per step: inserted or sent in an earlier round of this popup.
        done: Vec<bool>,
    },
    ExplainAsk {
        sel: usize,
    },
    Answer {
        scroll: usize,
    },
    /// The one screen that asks before a text goes somewhere (#3197), over the view it came from. Its safe
    /// button is lit, and Esc is the same as it.
    Ask {
        what: Asked,
        back: Box<View>,
        scroll: usize,
    },
    /// The new template's name is another one's (#3164), whose file held `there`. `free` is a name that
    /// was not taken.
    Taken {
        id: Id,
        there: String,
        free: Id,
    },
    /// Picking the words that become a place (#3164): from the first of [`App::picks`] that was lit to the
    /// one the keys are on.
    Words {
        from: usize,
        to: usize,
        /// A tap lit it, so the next tap takes all up to its word.
        tapped: bool,
    },
    /// Whether to delete `what`, a saved prompt (#3164).
    Delete {
        back: Box<View>,
        what: Doomed,
        scroll: usize,
    },
    /// More on a result (#3117): [`App::more`] for the view it came from.
    More {
        sel: usize,
        back: Box<View>,
    },
    /// The templates and the earlier prompts (#3193), in [`App::saved`].
    Saved,
    /// A template being filled in (#2923), drawn from [`App::fill`].
    Fill,
    /// What Claude would change to make a text reusable (#3124), drawn from [`App::reuse`].
    Reuse {
        sel: usize,
        /// `None` follows the selection. It opens on the text's start.
        scroll: Option<usize>,
    },
    /// One of these changes, in the boxes of [`App::reuse`] (#3162).
    Change,
    /// The boxes for the new template's name (#3162), in [`App::reuse`] too.
    Name,
    /// What was asked for the picked earlier prompt, and the prompt.
    Entry {
        scroll: usize,
    },
    /// What the agent of the pane does (#3312), drawn from [`App::agents`].
    Doing,
    /// The agents that need the person (#3313), for `/waiting`.
    Waiting {
        sel: usize,
    },
    /// More's "File references" (#365 child 5): the prompt basket's refs, one a row
    Basket {
        sel: usize,
    },
    Error {
        line: String,
        /// One line on what to do about it, when the failure is a known one.
        hint: Option<String>,
        cure: Cure,
    },
}

/// What may help after a call with no answer: the button that is lit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cure {
    /// The same words again.
    Again,
    /// Other words, as the same ones are likely to end the same way.
    Words,
    /// Nothing here: no call can be made.
    Elsewhere,
}

/// What [`View::Ask`] asks about.
#[derive(Clone, Debug, PartialEq)]
pub enum Asked {
    /// The whole text, to put in the pane or to send: words with their file references, or the prompt of
    /// an answer.
    Goes(String),
    /// A text of several lines for a pane that may run each one.
    Lines { text: String, send: bool },
    /// #2875: a send cockpit-panel refused: `lines` say why, as it wrote them, and `front` is the program
    /// in front of the pane now, empty when tmux did not say. With `risk` a yes asks once more. `text`
    /// is what a yes puts in the pane, as cockpit-panel kept it. Without it there is no yes.
    Refused {
        lines: Vec<String>,
        verb: &'static str,
        front: String,
        risk: Option<String>,
        text: Option<String>,
        /// The screen under it could not be read, so what "Go back" goes to may have no text.
        lost: bool,
    },
    /// The second question of a refused send, over the first.
    Anyway { verb: &'static str, risk: String, text: String },
    /// A text would take the place of words in the box that it was not made from (#2900).
    Words,
    /// Every file reference would go out of the basket.
    NoRefs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

/// One line above the body; it lasts until the view changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub level: Level,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    /// `paste` inserts; `send` inserts and presses Enter.
    pub verb: &'static str,
    pub text: String,
}

/// What a call carried when its reply came: the turn in flight, and the rounds
/// to give back if it is dropped.
#[derive(Clone, Copy)]
struct Carried {
    pending: bool,
    from: Option<usize>,
}

/// A question as it was shown: the turns up to and with it, and its index in
/// the batch its reply asked.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub text: String,
    pub options: Vec<Opt>,
    pub turns: Vec<Turn>,
    pub at: usize,
}

/// The user turn the failed or cancelled call in `r` was carrying, `back` being the view it went
/// out from. A panel that leaves with the call failed or in flight keeps its run without it too
/// (#2900), or the turn would go out twice when it comes back.
pub fn drop_pending_in(r: &mut Run, back: Option<&View>) {
    if std::mem::take(&mut r.pending_turn) {
        r.turns.pop();
        // a guess on a batch carried the turns of its later questions too
        if let (Some(View::Question { .. }), Some(s)) = (back, r.qstack.last()) {
            r.turns.truncate(s.turns.len());
        }
        if r.log.last().is_some_and(|(you, _)| *you) {
            r.log.pop();
        }
        if let Some(n) = r.guessed_from.take() {
            r.rounds = n;
        }
    }
}

/// Where one more round on a written text began: the text, or its box with the words for it, and the
/// conversation as it was. Until the round writes a text, each way out of it leads back there.
#[derive(Clone, Debug, PartialEq)]
pub struct Before {
    pub view: View,
    pub run: Run,
}

/// One request's conversation: the question rounds and, for Explain, the log.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub flow: Flow,
    pub turns: Vec<Turn>,
    /// Questions asked: a batch counts each of its questions when it comes.
    pub rounds: usize,
    pub max: usize,
    /// Every question shown, one entry each, so back goes one question at a time.
    pub qstack: Vec<Shown>,
    /// The questions of the batch on screen still to come, in order.
    pub ahead: Vec<Query>,
    pub question: String,
    pub options: Vec<Opt>,
    /// Explain's transcript: `(true, text)` is the user, `false` Claude.
    pub log: Vec<(bool, String)>,
    pub ready: Option<String>,
    /// What the last answer's call read, for the line under it. Not kept with the run.
    pub read: Option<String>,
    /// The model the call goes to.
    pub model: String,
    /// The last turn and log entry were added for the call in flight.
    pub pending_turn: bool,
    /// The rounds before a best guess or a change, so a cancelled one can be undone.
    pub guessed_from: Option<usize>,
    /// The pane that its answer and prompt are for, or its text once Esc left its question open. None before that.
    pub of: Option<Of>,
}

/// The pane that a text is for, as it was then. The text goes there only while it is still so.
#[derive(Clone, Debug, PartialEq)]
pub struct Of {
    pub cmd: String,
    /// Its work folder and the claude in it, as cockpit-panel read them ([`App::beside`]).
    pub beside: [String; 2],
}

/// What a call costs, in short and as a sentence.
type Cost = (&'static str, &'static str);
/// The name of what puts the box's words in the pane.
pub const AS_IS: &str = "Put my words in as they are";
/// What opening an earlier prompt does.
const OPENS: &str = "Opens the text, to put in this pane, send, copy or edit.";
const COST: Cost = ("1 paid call", "One paid call.");
/// The same where Claude may ask with no questions left, as the panel then asks once more by itself.
const COST_TWO: Cost = ("1 or 2 paid calls", "One paid call, or two if Claude still asks.");

/// What a button that opens a box says.
const FREE: &str = "Opens a box. Nothing is sent yet.";

/// `n` secrets that a call hides, for the short line. None to hide is not said.
fn hides(n: usize) -> Option<String> {
    (n > 0).then(|| format!("{} hidden", saved::count(n, "secret")))
}

/// The model's name as the panel shows it, `Sonnet`.
pub(super) fn spelled(model: &str) -> String {
    let (first, rest) = model.split_at(model.chars().next().map_or(0, char::len_utf8));
    first.to_uppercase() + rest
}

/// The line under a paid button: the model, the cost and what else is worth a word.
fn short(model: &str, cost: &str, more: impl IntoIterator<Item = String>) -> String {
    [spelled(model), cost.into()]
        .into_iter()
        .chain(more)
        .collect::<Vec<_>>()
        .join(" · ")
}

impl Run {
    /// Its log has an answer of Claude.
    pub fn answered(&self) -> bool {
        self.log.iter().any(|(you, _)| !you)
    }

    /// The question on screen as `(k, n)`: the k-th of the n its reply asked.
    pub fn place(&self) -> (usize, usize) {
        let k = self.qstack.last().map_or(0, |s| s.at) + 1;
        (k, k + self.ahead.len())
    }

    /// What its call costs. A write that asks with no questions left makes one more by itself, once
    /// ([`App::write_now`]).
    fn cost(&self) -> Cost {
        let told = self.turns.last().is_some_and(|t| t.text.ends_with(WRITE_NOW));
        if self.rounds >= self.max && !told && matches!(self.flow, Flow::Write { .. }) {
            COST_TWO
        } else {
            COST
        }
    }

    /// What the person typed to get here, each under the question that it answers. A picked option and a
    /// ready question are not typed.
    fn typed(&self) -> Vec<(String, String)> {
        let first = self.log.first().filter(|(_, t)| QUICK.iter().all(|(shown, _)| shown != t));
        let given = self.qstack.iter().filter_map(|s| {
            let t = &self.turns.get(s.turns.len())?.text;
            let own = t != BEST_GUESS && s.options.iter().all(|o| o.label != *t);
            own.then(|| (s.text.clone(), t.clone()))
        });
        first
            .map(|(_, t)| ("Your question".into(), t.clone()))
            .into_iter()
            .chain(given)
            .collect()
    }

    /// The person's `text` goes with the next call.
    fn say(&mut self, text: String) {
        self.turns.push(Turn { role: Role::User, text });
        self.pending_turn = true;
    }

    /// `text` is the answer to the last question.
    fn answer(&mut self, text: String) {
        if self.flow.is_qa() {
            self.log.push((true, text.clone()));
        }
        self.say(text);
    }

    /// Claude decides the question on screen and those of its batch still to come, in one call.
    fn guess(&mut self) {
        self.guessed_from = Some(self.rounds);
        self.rounds = self.max;
        for q in &self.ahead {
            self.turns.push(Turn {
                role: Role::User,
                text: BEST_GUESS.into(),
            });
            self.turns.push(Turn {
                role: Role::Assistant,
                text: asked(q),
            });
        }
        self.answer(BEST_GUESS.into());
    }

    /// `text` is one more question about the answer.
    fn follow(&mut self, text: String) {
        self.log.push((true, text.clone()));
        self.say(text);
        self.rounds = 0;
        self.qstack.clear();
        self.ahead.clear();
    }

    /// One more round of the write with `what` to change in the text `was`. It takes a question from the
    /// budget, but never past it: the owner's own word is not refused at zero.
    fn change(&mut self, what: &str, was: &str) {
        self.say(change_turn(what, was));
        self.guessed_from = Some(self.rounds);
        self.rounds = (self.rounds + 1).min(self.max);
    }

    /// The same write again as a prompt, for `chosen`. The answers given to Claude's questions go along, so
    /// it asks none of them again.
    fn as_prompt(&mut self, chosen: &str) {
        if let Flow::Write { out, .. } = &mut self.flow {
            *out = OutType::Prompt;
        }
        self.model = route(&self.flow, chosen).model;
    }

    /// The question on screen and those of its batch still to come, in words.
    pub fn left(&self) -> String {
        match self.ahead.len() {
            0 => "this question".into(),
            1 => "this and 1 more question".into(),
            k => format!("this and {k} more questions"),
        }
    }

    /// The person's words that the call is about.
    pub fn words(&self) -> &str {
        match &self.flow {
            Flow::Write { draft, .. } | Flow::Fix { draft } => draft,
            _ => self.log.iter().rfind(|(you, _)| *you).map_or("", |(_, t)| t),
        }
    }
}

/// What `turns` hold, for the sentence on what a call for `flow` sends.
fn said(flow: &Flow, turns: &[Turn]) -> Vec<String> {
    if flow.is_qa() {
        let what = if turns.len() == 1 {
            "your question"
        } else {
            "all that you and Claude said here"
        };
        return vec![what.into()];
    }
    let mut all = vec![];
    match turns.iter().filter(|t| t.role == Role::Assistant).count() {
        0 => {}
        1 => all.push("Claude's question with the answer".into()),
        _ => all.push("Claude's questions with the answers".into()),
    }
    match turns.iter().filter(|t| t.text.starts_with(CHANGE)).count() {
        0 => {}
        1 => all.extend(["your change".into(), "the text before it".into()]),
        n => all.extend([format!("your {n} changes"), "the texts before them".into()]),
    }
    all
}

/// How the turn of a change begins. The old text is in it.
const CHANGE: &str = "Change your text: ";

/// What a button on a result does (#3117).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Do {
    Put,
    Send,
    Copy,
    /// The words of a kind picked on a Claude pane, written again as a prompt.
    Prompt,
    Again,
    /// Asks what should change, for Claude to write the text again (#3123).
    Change,
    Edit,
    More,
    /// Asks Claude what changes from use to use (#3124).
    Reuse,
    /// Opens the picked change.
    Correct,
    /// Keeps the open change as its boxes have it.
    Keep,
    /// Takes the open change back.
    Drop,
    /// On to the template's name.
    Name,
    Save,
    /// Saves the new template beside the one that has its name.
    Both,
    /// Saves it in the place of that one.
    Over,
    /// The answers on [`View::Ask`].
    No,
    Yes,
    /// Asks whether to delete the saved template on screen.
    Delete,
    /// The answers to that.
    Stay,
    Gone,
    /// On to picking words, for a place made by hand.
    Place,
    /// Makes the picked words a place.
    Pick,
    /// Writes a text from the words in the box.
    Write,
    /// Fixes their spelling.
    Fix,
    /// Puts them in the pane.
    AsIs,
    /// Whether a write may read the pane's folder first.
    Explore,
    /// On to the list of kinds.
    Kind,
    /// Takes the next model.
    Model,
    /// On to the prompt basket.
    Refs,
    /// The settings, over the panel.
    Settings,
    /// The question of Claude's that Esc left open.
    Question,
    /// Back to the last answer.
    Reopen,
    /// The saved prompts, and the questions about the screen.
    Saved,
    Ask,
    /// Back to the box.
    Back,
    /// Runs the lit command.
    Open,
    /// Opens the picked saved prompt: a template to fill in, any other as its text.
    Use,
    /// On to the places of the picked template, to change them.
    Rework,
    /// On to what was asked for the picked earlier prompt.
    Asked,
    /// Row `i` of the question on screen.
    Answer(usize),
    /// Row `i` of the questions about the screen.
    Quick(usize),
    /// Row `i` of the kinds.
    This(usize),
    /// Sends the line typed in a one-line box.
    Say,
    /// Opens the box for one more question about the answer.
    Follow,
    /// Takes the picked file reference out of the basket, or all of them.
    TakeOut,
    TakeAll,
    /// Ends the call that is out.
    Cancel,
    /// Makes the call that got no answer once more.
    Retry,
    /// Back to where that call came from.
    Return,
}

const CLOSED: &str = "this pane has closed: nothing can be sent, but copying still works";

/// What a frame showed that a tap or an Enter must not answer unread. Two frames that differ here
/// are two screens, and the selection moving is not in it.
#[derive(PartialEq)]
pub struct Seen {
    view: std::mem::Discriminant<View>,
    /// Claude's question, by its number, and whether it is scrolled away from its options.
    question: Option<(usize, bool)>,
    /// The panel's own question, by its number.
    asked: Option<usize>,
    /// How often a button did something: what is there after it is new, also on the same screen.
    acts: usize,
    /// A row that a press only showed is to be read first.
    shows: usize,
    help: bool,
    /// The card of a window that is too small is drawn in the body's place.
    tiny: bool,
    /// It goes with the room.
    tablet: bool,
    /// The buttons move with it.
    last: Size,
    /// The list of commands stands over the buttons.
    list: bool,
}

/// Keys that came closer than a person types, and what was picked before the first of them.
struct Burst {
    view: View,
    lit: usize,
    /// The box or button of a view with boxes.
    at: Option<usize>,
    /// Text, or a line's end that pressed nothing, is in it, so it is a paste.
    text: bool,
}

/// Whether `k` only moves what is lit or picked.
fn moves(k: KeyEvent) -> bool {
    matches!(
        k.code,
        KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down | KeyCode::Char('j' | 'k')
    )
}

pub struct App {
    pub pane: String,
    pub cap: Capture,
    pub session: Option<Session>,
    pub view: View,
    /// What was typed in a one-line box and not sent, once Esc left it. An open box holds its own.
    pub asides: Vec<Aside>,
    /// Those that no box leads to any more, until a tmux buffer has them.
    pub gone: Vec<String>,
    /// They are to be put in one now: once as they come, and once by the next panel, never at each key.
    loads: bool,
    /// The lit button of the view's row.
    pub lit: usize,
    /// The lit row of the list of commands over the box, while it is open ([`App::commands`]).
    pub list: Option<usize>,
    pub last: Last,
    /// The screen that the pane's last lines were opened on ([`App::last_here`]).
    last_on: Option<(std::mem::Discriminant<View>, usize, u64)>,
    pub draft: String,
    /// The draft's cursor, as [`View::Input`]'s `cur`.
    pub cur: usize,
    pub out: OutType,
    /// The model the panel starts on, from `@cockpit_panel_model`, as an index of [`MODELS`].
    pub model: usize,
    /// The one picked over it in More, which alone is kept with the work: the option stands otherwise.
    pub picked: Option<usize>,
    /// More's "Read the project files first": a write may read the pane's folder first (#416). Kept
    /// for the panel's life and across a hide, never on a file of its own.
    pub explore: bool,
    /// The pane, as captured when the panel opened, runs where its folder is:
    /// [`is_local`]. A resume's older command does not change it.
    local: bool,
    /// [`App::explore_dir`]'s answer, worked out once: Busy asks it every frame.
    explore_root: OnceCell<Result<PathBuf, String>>,
    /// The panel's effort, as its calls get it ([`Effort::from_env`]): it picks what a
    /// local Explain reads (#1666).
    effort: Effort,
    /// The time limit of a call with none of its own, from `@cockpit_panel_timeout`.
    pub limit: Duration,
    /// Why the panel makes no call: one of its options is wrong ([`Fail::Setting`]) or could not be read
    /// ([`Fail::Unread`]).
    pub refused: Option<Fail>,
    pub run: Option<Run>,
    /// Set by a transition, cleared by [`App::launch`], which owns the fork.
    pub pending: bool,
    pub req: Option<Request>,
    pub started: Option<Instant>,
    /// The screen's secrets, its window's name included, counted by the
    /// envelope's own call, for the lines that say what a call sends.
    pub screen_hidden: usize,
    /// The last key was the end of a pasted line ([`App::key_at`]).
    lines: bool,
    /// The keys that came together with the last one.
    burst: Option<Burst>,
    /// The last call's envelope's count, split by where each secret was (#964).
    sent: SentHidden,
    /// The call's limit, from [`Call`] at launch; zero until a call goes out.
    pub timeout: Duration,
    pub busy_back: Option<View>,
    pub note: Option<Note>,
    /// What `^U` cleared or was deleted as marked in Compose, and in each one-line box.
    cleared: HashMap<Option<(InputKind, String)>, Cleared>,
    /// Counts [`App::say`] calls, so a key can tell a note it set from an old one.
    said: u64,
    pub action: Option<Action>,
    /// Opened again by the wrapper after an action: keys typed during the
    /// handover were meant for a screen not yet drawn.
    pub reopened: bool,
    /// The pane has closed ([`App::pane_closed`]), which the title goes on saying.
    pub closed: bool,
    /// The watch on the pane this panel is for, which takes [`App::sign`]; None with no tmux.
    pub watch: Option<std::sync::mpsc::Sender<crate::push::Look>>,
    /// The panel's own pane, whose size follows the text ([`App::grows`]); None with no tmux.
    pub own: Option<String>,
    /// The rows it asked for last, for which screen and at how many columns.
    asked_rows: Option<(Seen, u16, usize)>,
    pub press: Press,
    /// Whether the pane's border names the view ([`crate::chrome::named`]), so the first row does not.
    pub named: bool,
    /// The files that brought work back, until [`App::unhid_held`] deletes them. The pane's own kept file stays.
    unhid: Vec<PathBuf>,
    /// The last key or tap asked for the settings popup.
    popped: bool,
    /// A panel's draft is kept on this pane already (an ask left it so), and the pane keeps one.
    pub hide_taken: bool,
    /// The pane's kept file, which this panel writes as it goes and at each way out ([`super::save`]).
    pub kept_file: Option<PathBuf>,
    /// The pane's prompt basket (#365 child 5), read at open: the refs a send
    /// from Compose carries, expanded after the draft.
    pub basket: Vec<crate::refs::Ref>,
    /// The basket's option text as last read or written: what a send leaves in
    /// `.basket`, so the clear matches even when a gone file's ref was dropped
    /// on read (review-534); empty when the App holds no basket of the pane's.
    pub basket_raw: String,
    /// The pane runs Claude Code (`basket::is_claude`): refs go as `@path#La-b`.
    pub claude: bool,
    /// The basket as the question on screen would send it, until it acts.
    basket_body: Option<String>,
    /// The basket as sent with the action, for cockpit-panel to clear once the
    /// paste lands (`<action>.basket`).
    pub sent_basket: Option<String>,
    /// Where esc in Compose goes when an answer's "Edit it here" opened it (#365, owner's D3):
    /// the answer, its thread kept. After a write or a fix from there it is the last answer.
    pub compose_back: Option<View>,
    /// The last answer that is not on screen any more, which the box leads back to.
    pub past: Option<Past>,
    /// The conversation whose question Esc left open, on the last question that was reached.
    pub asked: Option<Past>,
    /// The work folder and the claude that this panel is for, from cockpit-panel.
    pub beside: [String; 2],
    /// The draft as an edit last filled it from a text on screen: until it is edited, losing it loses
    /// nothing the person typed. A template's text with typed answers is not kept here.
    filled: String,
    /// What the next key answers, read through [`App::again`]. Only [`App::ask_first`] sets it.
    again: Option<Again>,
    /// How many were asked.
    asks: usize,
    /// How often [`App::act_on`] was called.
    acts: usize,
    /// The templates' folder (#2922), `None` when nothing names one. [`App::new`] names none, so no test
    /// reaches the person's own: `panel` in main.rs sets it.
    pub templates: Option<PathBuf>,
    pub quit: bool,
    /// The step this run was resumed for, and its verb: the mark says what was done.
    pub last_step: Option<(usize, &'static str)>,
    /// Body rows on screen and the furthest scroll, from the last frame.
    pub room: usize,
    pub bottom: usize,
    /// The `?` overlay's first row while open, measured by [`App::fit`]: arrows
    /// scroll it, any other key only closes it.
    pub help: Option<usize>,
    /// The last frame was under the panel's floor: only esc and ^C act.
    pub tiny: bool,
    /// The panel is for a finger: it has the tablet's form while the window has room for that.
    pub touch: bool,
    /// Tablet presentation: tall tiles, tap buttons. [`App::form`] sets it at each draw.
    pub tablet: bool,
    /// Text for the event loop to copy.
    pub copy: Option<String>,
    /// Under Termux, whose OSC limit is lower: see [`COPY_TERMUX`].
    pub termux: bool,
    /// When the screen takes an Enter or a tap.
    pub wait: Wait<Seen>,
    pub before: Option<Before>,
    /// The guard for the first view: longer after a resume.
    first_guard: u64,
    /// What changed since the user last looked (#1000, #935): Explain's list,
    /// from the collector the panel holds for its life. `None` collects nothing:
    /// [`App::new`] installs none, the panel's `main` does.
    pub changes: Option<Looks>,
    /// The folder each written prompt is kept in (#2920), or why there is none. `None` keeps
    /// nothing: [`App::new`] sets none, the panel's `main` does.
    pub history: Option<Result<PathBuf, String>>,
    /// The work folder and the repo of the earlier prompt that is open, which its text was written in.
    /// While it is set, Esc on a text with no run goes back to the Saved prompts list, which clears it.
    /// Then its project's name as that list had it, when it is not this pane's.
    pub entry: Option<(String, Option<String>, Option<String>)>,
    /// That prompt is what the line in the box looked for, also in a panel that came back.
    pub by_search: bool,
    /// The Saved prompts list, from when it opens until its way back to the box: what is opened from it
    /// goes back to it.
    pub saved: Option<List>,
    /// The earlier prompts that the line in the box looks in, also while one of them or the last prompt is open: that
    /// goes back to the box.
    pub found: Option<List>,
    /// What the agents do, read while [`View::Doing`] or [`View::Waiting`] is on.
    pub agents: Option<Agents>,
    /// The list of [`View::Waiting`], from the first of those reads on.
    pub(crate) waiting: Option<Waiting>,
    /// The agent that the closing panel goes to.
    pub opens: Option<Box<Pane>>,
    /// The width, the text and the rows of the long text last read by scrolling, for its next frame.
    pub wrapped: RefCell<(usize, String, Vec<String>)>,
    /// Where the last frame drew each word that can be picked.
    pub cells: RefCell<Vec<words::Cell>>,
    /// The text that "Reuse it" would send, and how many secrets it has: the buttons are made a few times for each
    /// key, and the search takes milliseconds.
    searched: RefCell<(String, usize)>,
    /// The first line of the body that the last frame drew.
    pub top: Cell<usize>,
    /// The view the wheel or a tap was on, and the first line on screen since then.
    wheeled: Option<(std::mem::Discriminant<View>, usize)>,
    /// The rows of the last frame that hold the view's text: the first, and the one after the last.
    pub text_at: Cell<Rect>,
    pub drag: Option<Drag>,
    /// What is marked in the box of a view, as a range of its text.
    pub mark: Option<(std::mem::Discriminant<View>, Range<usize>)>,
    /// Marked text was deleted in the box of this view, and only typing came since: the way back stays on screen.
    undo: Option<std::mem::Discriminant<View>>,
    /// Where the last frame drew the boxes that take text.
    pub boxes_at: RefCell<Vec<BoxAt>>,
    /// The last frame had the whole picked row, or as much as fits, or its screen has none.
    pub seen: Cell<bool>,
    /// Which lines of the list of what changed the last frame had, each to its last row.
    pub listed: RefCell<Range<usize>>,
    /// How often a press only showed a row.
    shows: usize,
    /// "Reuse it" (#3124), from its button until the template is saved.
    pub reuse: Option<Reuse>,
    /// The template being filled in (#2923), from the list until the way back to it. One with no
    /// places shows its text as a result.
    pub fill: Option<Fill>,
    /// The form that Esc left unfinished. There is one: a second one takes its place.
    pub unfinished: Option<Unfinished>,
    /// The entry of a text just written or filled in, until [`App::keep_written`] writes it.
    written: Option<serde_json::Value>,
    /// The history has what the run wrote last.
    pub kept: bool,
    /// A panel on a real pane, set by main after [`App::new`] (#1354): it reads its
    /// pane again before each call, off the UI thread. A fixture's is false.
    pub live: bool,
    /// The envelope on its way from the thread [`App::busy`] started, or why it was not
    /// built: a live pane tmux could not read again (#1376).
    building: Option<std::sync::mpsc::Receiver<Result<Envelope, String>>>,
    /// The pending Explain's envelope waits for its what-changed list (#1633):
    /// [`App::launch`] builds it once [`Looks::waiting`] is over.
    list_wait: bool,
}

/// The secrets a call's envelope hid, by where they were: the screen with its
/// window, the repo block a write sends or the code an Ask sends, and the
/// conversation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SentHidden {
    pub screen: usize,
    pub repo: usize,
    pub talk: usize,
}

impl App {
    pub fn new(pane: &str, cap: Capture) -> App {
        // the envelope's own call (#964); the window's name labels every screen sent (#937)
        let (_screen, _name, screen_hidden) = redact_screen(&cap);
        let local = is_local(&cap.cmd);
        App {
            pane: pane.into(),
            session: session_state(&cap.screen, &cap.cmd, cap.agent.is_some()),
            out: usual(&cap),
            cap,
            view: View::Compose,
            lit: 0,
            list: None,
            last: Last::default(),
            last_on: None,
            draft: String::new(),
            cur: 0,
            model: 0,
            picked: None,
            explore: false,
            local,
            explore_root: OnceCell::new(),
            effort: Effort::from_env(),
            limit: Call::from_env().timeout,
            refused: None,
            run: None,
            pending: false,
            req: None,
            started: None,
            screen_hidden,
            lines: false,
            burst: None,
            sent: SentHidden::default(),
            timeout: Duration::ZERO,
            busy_back: None,
            note: None,
            cleared: HashMap::new(),
            said: 0,
            action: None,
            hide_taken: false,
            kept_file: None,
            basket: vec![],
            basket_raw: String::new(),
            claude: false,
            basket_body: None,
            sent_basket: None,
            asides: vec![],
            gone: vec![],
            loads: false,
            compose_back: None,
            past: None,
            asked: None,
            beside: Default::default(),
            filled: String::new(),
            again: None,
            saved: None,
            found: None,
            agents: None,
            waiting: None,
            opens: None,
            fill: None,
            unfinished: None,
            wrapped: RefCell::default(),
            cells: RefCell::default(),
            searched: RefCell::default(),
            top: Cell::default(),
            wheeled: None,
            text_at: Cell::default(),
            mark: None,
            undo: None,
            boxes_at: RefCell::default(),
            drag: None,
            seen: Cell::new(true),
            listed: RefCell::default(),
            shows: 0,
            asks: 0,
            acts: 0,
            templates: None,
            reopened: false,
            closed: false,
            unhid: vec![],
            popped: false,
            watch: None,
            own: None,
            asked_rows: None,
            press: Press::None,
            named: false,
            quit: false,
            last_step: None,
            room: 0,
            bottom: 0,
            help: None,
            tiny: false,
            touch: false,
            tablet: false,
            copy: None,
            termux: false,
            wait: Wait::default(),
            before: None,
            first_guard: TAP_GUARD_MS,
            changes: None,
            history: None,
            entry: None,
            by_search: false,
            reuse: None,
            written: None,
            kept: false,
            live: false,
            building: None,
            list_wait: false,
        }
    }

    /// The panel that sent something, back where it was: `back` is its [`hide_body`](super::action::hide_body),
    /// which has all that the run before held, so the kept file that it wrote beside the send is this panel's
    /// once it reads too. When `back` can't be read, the words that were kept beside the send come back: from
    /// the kept file, or from the text at `action` when no file could keep them.
    fn comes_back(&mut self, back: &Path, now: u64, action: &Path) -> Result<(), String> {
        let read = super::action::read_hidden(back, &self.pane, now).map(|h| self.unhide_in(h, None));
        self.note = None;
        // the kept file is this panel's only when it is still the one that the run before had as its own, which
        // that run wrote beside the send. Any other is another panel's, and is neither taken nor read
        let knew = std::fs::read_to_string(action.with_extension("mine")).unwrap_or_default();
        let _ = std::fs::remove_file(action.with_extension("mine"));
        let kept = self.kept_file.clone().filter(|f| super::save::same(f, &knew));
        match (&read, kept) {
            (Ok(()), Some(kept)) => super::save::took(&kept),
            (Ok(()), None) => {}
            (Err(e), kept) => {
                let f = back.display();
                crate::out::err_line(format_args!("cockpit-tui: cannot bring the panel back from {f}: {e}"));
                self.draft = std::fs::read_to_string(action.with_extension("draft")).unwrap_or_default();
                if let Some(kept) = kept {
                    self.unhide_file(&kept, now, action);
                }
            }
        }
        // held here now
        self.unhid.extend(Some(action.with_extension("draft")).filter(|f| f.exists()));
        read
    }

    /// Back on the steps after the wrapper ran the action of one. `last` is `ok:<verb>`,
    /// `pasted:<why>` when the text is in the pane and nothing pressed its Enter, or `failed:<why>`.
    pub fn resumed(&mut self, back: &Path, last: &str, now: u64, action: &Path) {
        if let Err(e) = self.comes_back(back, now, action) {
            return self.say(Level::Error, format!("could not reopen the steps: {e}"));
        }
        let View::Steps { sel, .. } = self.view else { return };
        let n = sel + 1;
        let clean = |why: &str| -> String { sanitize(why).replace('\n', " ").chars().take(200).collect() };
        match last.split_once(':') {
            Some((how @ ("ok" | "pasted"), said)) => {
                let h = sent(self);
                (self.view, self.draft, self.cur) = (h.view, h.draft, h.cur);
                let (verb, level, note) = match (how, said) {
                    ("pasted", why) => ("paste", Level::Warn, format!("step {n}: {}", clean(why))),
                    (_, "send") => ("send", Level::Info, format!("step {n} sent")),
                    _ => ("paste", Level::Info, format!("step {n} inserted")),
                };
                self.last_step = Some((sel, verb));
                self.say(level, note);
            }
            Some(("failed", why)) => self.say(Level::Error, format!("step {n} was not sent: {}", clean(why))),
            _ => self.say(Level::Error, format!("step {n}: no word on how it went")),
        }
    }

    /// #2875: cockpit-panel reopens a send it refused on `--resume <back> --last refused:<last>`: `back`
    /// is the hidden body of the view the send came from ([`hide_body`](super::action::hide_body)),
    /// restored as a hidden panel is, with the refusal drawn over it. `last`'s first line is the
    /// verb, a tab, the program in front of the pane now (empty when tmux did not say), a tab and
    /// the text's line count, with a tab and `menu` when Claude is on one (#3198), then the box's
    /// lines, at most five. A menu, a shell in front, none named, or a multi-line text the program
    /// may run line by line ([`line_hazard`]) makes a yes ask once more.
    pub fn refused_file(&mut self, back: &Path, last: &str, now: u64, action: &Path) {
        // on the question itself, as any key clears a note
        let mut lost = vec![];
        if let Err(e) = self.comes_back(back, now, action) {
            lost.push(format!("The screen you sent from could not come back: {e}"));
        }
        let (head, why) = last.split_once('\n').unwrap_or((last, ""));
        let mut head = head.split('\t');
        let (verb, front) = (head.next().unwrap_or(""), head.next().unwrap_or(""));
        let n: usize = head.next().and_then(|n| n.parse().ok()).unwrap_or(1);
        let verb = if verb == "send" { "send" } else { "paste" };
        let front: String = sanitize(front).chars().take(20).collect();
        let risk = if head.next() == Some("menu") {
            Some("Claude may take the text as its answer.".into())
        } else if front.is_empty() {
            Some("The panel can't tell what is in front there.".into())
        } else {
            (is_shell(&front) || line_hazard(n, &front)).then(|| format!("{front} may run each line as a command."))
        };
        let unread = !lost.is_empty();
        let text = std::fs::read_to_string(back.with_extension("text")).ok().filter(|t| !t.is_empty());
        if text.is_none() {
            lost.push("The text can't be shown, so it is not sent from here. Copy still copies it.".into());
        }
        let why = why.lines().take(5).map(String::from);
        let lines = lost
            .into_iter()
            .chain(why)
            .map(|l| sanitize(&l).chars().take(200).collect())
            .collect();
        let under = std::mem::replace(&mut self.view, View::Busy);
        self.asks_now(
            Asked::Refused {
                lines,
                verb,
                front,
                risk,
                text,
                lost: unread,
            },
            under,
        );
    }

    fn asks_now(&mut self, what: Asked, back: View) {
        self.note = None;
        self.asks += 1;
        self.lit = 0;
        self.view = View::Ask {
            what,
            back: Box::new(back),
            scroll: 0,
        };
    }

    fn ask_key(&mut self, k: KeyEvent) {
        match k.code {
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right | KeyCode::Enter => {
                self.note = None;
                self.row_key(k.code, self.view.clone());
            }
            KeyCode::Esc => self.ask_no(),
            c => {
                let View::Ask { scroll, .. } = &self.view else { return };
                let to = self.scrolled(c, *scroll);
                if let (Some(to), View::Ask { scroll, .. }) = (to, &mut self.view) {
                    *scroll = to;
                }
            }
        }
    }

    fn ask_no(&mut self) {
        let View::Ask { what, back, .. } = std::mem::replace(&mut self.view, View::Compose) else {
            return;
        };
        if matches!(what, Asked::Goes(_)) {
            self.basket_body = None;
        }
        self.view = *back;
        (self.lit, self.asks) = (self.first_lit(), self.asks + 1);
    }

    fn ask_yes(&mut self) {
        let View::Ask { what, back, .. } = self.view.clone() else { return };
        match what {
            Asked::Goes(_) => {}
            Asked::Lines { text, send } => self.act(if send { "send" } else { "paste" }, text, *back),
            Asked::Refused {
                verb,
                risk: Some(risk),
                text: Some(text),
                ..
            } => self.asks_now(Asked::Anyway { verb, risk, text }, self.view.clone()),
            Asked::Refused { .. } | Asked::Anyway { .. } => {
                let back = unasked(*back);
                if !self.stays_closed(&back) {
                    self.refused_out("anyway", back);
                }
            }
            Asked::Words => {
                self.view = *back;
                self.edit();
            }
            Asked::NoRefs => {
                self.view = *back;
                self.keep_refs(vec![], 0);
            }
        }
    }

    /// A refused send goes on in cockpit-panel, which kept its text and reads the pane again first.
    fn refused_out(&mut self, act: &'static str, back: View) {
        self.view = back;
        self.action = Some(Action {
            verb: act,
            text: String::new(),
        });
        self.exit();
    }

    /// The kept file `--resume <file> --last kept` names, back where it was, with the work folder that the
    /// panel was for (#1344); or a note on why it was dropped. Its text then goes beside `action`, where
    /// cockpit-panel keeps each unsent.* as the panel closes. A file with no text to read stays. `now` is unix seconds: a state dated after it is refused.
    pub fn unhide_file(&mut self, file: &Path, now: u64, action: &Path) {
        let (read, was, text) = super::action::read_kept(file, &self.pane, now);
        match read {
            Ok(mut h) => {
                // what it holds has its own pane with it or is for none, so new words are for the pane of now
                if was.is_none() {
                    h.cmd.clone_from(&self.cap.cmd);
                }
                self.unhide_in(h, was.as_deref());
                self.unhid.push(file.into());
                // its work is held here now, so the panel may write it
                super::save::took(file);
            }
            Err(e) => {
                let f = file.display();
                crate::out::err_line(format_args!("cockpit-tui: cannot bring the hidden panel back from {f}: {e}"));
                let out = if text.is_empty() {
                    Err("no text in it can be read".to_string())
                } else {
                    super::action::fresh(&action.with_file_name("unsent.0"), &text).map_err(|e| e.to_string())
                };
                if let Err(no) = out {
                    return self.say(Level::Error, format!("the kept work can't be opened: {e}; it stays in {f}: {no}"));
                }
                let to = "its text goes to a tmux buffer as this panel closes";
                self.say(Level::Error, format!("the kept work was dropped: {e}; {to}"));
                drop_state(file);
                super::save::open(file);
            }
        }
    }

    /// #3008: the state [`App::unhide_file`] read goes, as does the draft a refused send left, once [`keep_set`](super::action::keep_set)
    /// holds what it brought back.
    /// `own` is the pane's kept file, which stays: the panel writes it from now on ([`super::save`]).
    pub fn unhid_held(&mut self, own: Option<&Path>) {
        let gone = self.unhid.drain(..).filter(|f| Some(f.as_path()) != own);
        gone.for_each(|f| drop_state(&f));
    }

    /// Back where it was, `was` being the work folder the panel was hidden on, as
    /// cockpit-panel kept it beside the state (#1344), when it kept one. Nothing is inserted or
    /// sent: the draft and the reply wait for a key, and the first view gets the resume's tap guard.
    pub fn unhide_in(&mut self, h: Hidden, was: Option<&str>) {
        // the wrapper's guard checks what it was written for
        let now = std::mem::replace(&mut self.cap.cmd, h.cmd);
        self.session = session_state(&self.cap.screen, &self.cap.cmd, self.cap.agent.is_some());
        (self.view, self.run, self.before) = (h.view, h.run, h.before);
        (self.fill, self.reuse) = (h.fill, h.reuse);
        (self.compose_back, self.asides, self.entry) = (h.compose_back, h.asides, h.entry);
        self.by_search = h.by_search;
        (self.past, self.asked, self.unfinished) = (h.past, h.asked, h.unfinished);
        (self.loads, self.gone) = (!h.gone.is_empty(), h.gone);
        (self.draft, self.cur, self.out, self.picked) = (h.draft, h.cur, h.out, h.picked);
        if self.picked.is_none() {
            // no model was picked, so the next call of a kept conversation goes by the option as it is now
            let first = self.chosen();
            let before = self.before.iter_mut().map(|b| &mut b.run);
            let past = self.past.iter_mut().chain(&mut self.asked).map(|p| &mut p.run);
            for r in self.run.iter_mut().chain(before).chain(past) {
                r.model = route(&r.flow, first).model;
            }
        }
        let of = self.of();
        let past = self.past.iter_mut().map(|p| &mut p.run);
        for r in self.run.iter_mut().chain(past).filter(|r| r.answered()) {
            r.of.get_or_insert_with(|| of.clone());
        }
        self.kept = h.kept;
        if matches!(under_box(&self.view), View::ExplainAsk { .. }) {
            self.look_ahead();
        }
        self.lit = self.first_lit();
        // the pane may run ssh by now: its folder is then the client's, never read
        self.explore = h.explore && self.explore_dir().is_ok();
        self.first_guard = RESUME_GUARD_MS;
        let mut back = "back where you left it".to_string();
        let mut stale = None;
        if let Some(f) = &mut self.fill {
            stale = f.stale(self.templates.as_deref());
        }
        let names = held(self).names();
        if !names.is_empty() {
            back.push_str(&format!(": {names}"));
        }
        if let Some(why) = &stale {
            back.push_str(&format!("; {why}"));
        }
        // a text that has a pane of its own is refused by that one
        let of = self.of_text().cloned();
        let ran = of.as_ref().map_or(&self.cap.cmd, |of| &of.cmd);
        let moved = now != *ran;
        if moved {
            let was = ran;
            back.push_str(&format!("; the pane now runs {now}, not {was}, so a paste is refused"));
        }
        let dropped = h.explore && !self.explore;
        if dropped {
            back.push_str("; explore is off, as this pane's folder cannot be read");
        }
        // the old turns were about that folder: the user is told it moved (#1354)
        let was = of.as_ref().map(|of| of.beside[0].as_str()).or(was);
        let left = was.filter(|w| !w.is_empty() && *w != self.work_dir());
        if let Some(w) = left {
            let (now, w) = (shown_dir(self.work_dir()), shown_dir(w));
            back.push_str(&format!("; the folder is now {now}, not {w}"));
        }
        let warn = moved || dropped || left.is_some() || stale.is_some();
        self.say(if warn { Level::Warn } else { Level::Info }, back);
    }

    /// The pane that this panel is for.
    pub fn of(&self) -> Of {
        Of {
            cmd: self.cap.cmd.clone(),
            beside: self.beside.clone(),
        }
    }

    /// The pane that the text on screen is for, when it is an answer's, came of a question that Esc left open, or is of a
    /// template's answers that were left. Any other is for the panel's.
    pub fn of_text(&self) -> Option<&Of> {
        match under(under_box(&self.view)) {
            View::Answer { .. } | View::Result { .. } | View::Steps { .. } => self.run.as_ref()?.of.as_ref(),
            View::Fill => self.fill.as_ref()?.of.as_ref(),
            _ => None,
        }
    }

    pub fn screen_lines(&self) -> usize {
        if self.cap.screen.is_empty() {
            0
        } else {
            self.cap.screen.split('\n').count()
        }
    }

    /// The model a call is asked for, `auto` for the panel's own rules.
    pub fn chosen(&self) -> &'static str {
        MODELS[self.picked.unwrap_or(self.model)]
    }

    pub fn write_route(&self) -> Route {
        route(&self.write_flow(), self.chosen())
    }

    fn write_flow(&self) -> Flow {
        Flow::Write {
            draft: self.draft.clone(),
            out: self.out,
        }
    }

    /// The kind that a write makes now.
    fn kind(&self) -> Kind {
        KINDS.into_iter().find(|x| x.out == self.out).unwrap_or(KINDS[0])
    }

    /// The multi-line hazard of pasting `text` into this pane, if any.
    pub fn line_warning(&self, text: &str) -> Option<String> {
        let n = lines_of(text);
        line_hazard(n, &self.cap.cmd).then(|| format!("⚠ {n} lines – '{}' may run each line", self.cap.cmd))
    }

    pub fn key(&mut self, k: KeyEvent) {
        if k.kind != KeyEventKind::Press {
            return;
        }
        if !self.shows_picked(&k) {
            self.press(k);
        }
    }

    /// `k` with the picked row on the screen, or one that needs none.
    fn press(&mut self, k: KeyEvent) {
        let (was, said) = (std::mem::discriminant(&self.view), self.said);
        self.unwheel();
        self.handle(k);
        self.settle(was, said);
    }

    /// A tap on a hit rect: the key it stands for, or an entry by index. The
    /// selection moves first, so a `Pick` is the Enter the keys would press.
    /// Dropped within [`TAP_GUARD_MS`] of a new view: the cell under the finger
    /// may now hold the confirming button. `now` is the loop's clock, like `tick`.
    pub fn tap(&mut self, t: Tap, now: u64) {
        match t {
            Tap::Key(k) if self.quit => self.closing(k, now),
            _ if self.quit => {}
            _ => {
                self.tapped(t, now);
                self.shuts(now);
            }
        }
    }

    fn tapped(&mut self, t: Tap, now: u64) {
        // a tap that acts starts the wait itself, as a row or a word takes two. Under the floor none is taken: the
        // card shows nothing one could be meant for
        if !self.wait.press(now, false) || self.tiny {
            return;
        }
        let i = match t {
            Tap::Key(k) => return self.key(k),
            Tap::Button(i) => {
                if self.help.is_some() || self.lights(i, self.lit, &self.buttons(&self.view), Some(now)) {
                    return;
                }
                return self.key(KeyEvent::from(KeyCode::Enter));
            }
            Tap::Last(i) => {
                if self.help.is_none() && self.again.take().is_none() {
                    self.last.lit = None;
                    // after a word the keys go back to the box, or stay on the button or the answer that was lit
                    if !self.last.words().is_empty() && matches!(self.view, View::Compose | View::Input { .. }) {
                        self.lit = 0;
                    }
                    self.press_last(Some(i));
                    self.wait.guard_taps(now);
                }
                return;
            }
            Tap::Pick(i) | Tap::Select(i) | Tap::Show(i) => i,
        };
        let whole = !matches!(t, Tap::Show(_));
        if self.help.is_some() {
            return;
        }
        if self.again.take().is_some() {
            return;
        }
        // what is tapped stays where it is, for a second tap on it, unless some of it is cut off
        if !whole {
            self.follow();
        } else {
            self.window(self.top.get());
        }
        // the lit row of any other list opens something
        let reads = self.rows().is_some_and(|(sel, all)| self.lights(i, sel, &all, Some(now)));
        self.last.lit = None;
        match &mut self.view {
            View::ExplainAsk { sel } | View::More { sel, .. } => *sel = i,
            View::Waiting { sel } => (*sel, self.lit) = (i, 0),
            View::Steps { sel, .. } | View::Basket { sel } | View::Kinds { sel } => *sel = i,
            View::Question { sel, .. } => *sel = i,
            View::Saved => {
                let Some(l) = &mut self.saved else { return };
                (l.sel, self.lit) = (i, 0);
            }
            View::Compose if self.list.is_some() => {
                match &mut self.found {
                    Some(l) => l.sel = i,
                    None => self.list = Some(i),
                }
                self.lit = 0;
            }
            // the first tap picks a word, and the next one takes all up to it
            View::Words { from, tapped, .. } => {
                let (a, more) = (*from, *tapped);
                // the second half of a double tap: the last word is still to come
                if more && i == a {
                    return;
                }
                let more = more && self.picks().is_some_and(|p| p.joined(a, i));
                self.view = View::Words {
                    from: if more { a } else { i },
                    to: i,
                    tapped: !more,
                };
                if more {
                    self.wait.guard_taps(now);
                }
                return;
            }
            // a tap on the picked change opens it, but not the second half of a double tap
            View::Reuse { sel, .. } if *sel == i && whole => return self.act_on(Do::Correct, self.view.clone()),
            View::Reuse { sel, .. } => {
                *sel = i;
                self.lit = 1;
                self.wait.guard_taps(now);
            }
            View::Fill | View::Change | View::Name => {
                let Some(b) = self.boxes_mut() else { return };
                b.pick(i);
                self.lit = 0;
                if whole && self.on_whom() {
                    self.switch_whom();
                }
            }
            _ => return,
        }
        if matches!(t, Tap::Pick(_)) && !reads {
            self.press(KeyEvent::from(KeyCode::Enter));
        }
    }

    /// The picked row and the rows of a view whose rows are pressed, as the buttons they are.
    pub fn rows(&self) -> Option<(usize, Vec<Button<Do>>)> {
        let of = |n: usize, act: fn(usize) -> Do| (0..n).map(|i| self.button(act(i), &self.view)).collect();
        Some(match &self.view {
            View::More { sel, back } => (*sel, self.more(back)),
            // the options, the person's own answer, and a guess
            View::Question { sel, .. } => (*sel, of(self.run.as_ref().map_or(0, |r| r.options.len() + 2), Do::Answer)),
            View::ExplainAsk { sel } => (*sel, of(QUICK.len() + 1, Do::Quick)),
            View::Kinds { sel } => (*sel, of(self.kinds().len(), Do::This)),
            _ => return None,
        })
    }

    /// Button `i` of `all` is chosen while `lit` is lit, by a tap at `tap` or by its digit. True: one
    /// that takes two is only lit by it, and the line then says what it does. A digit does what it says at once where the
    /// line on the screen has the same cost. The second half of a double tap does not press it.
    fn lights(&mut self, i: usize, lit: usize, all: &[Button<Do>], tap: Option<u64>) -> bool {
        // with a word of the pane's last lines lit no button is, and the line is the word's
        let lit = self.last.lit.take().map_or(lit, |_| usize::MAX);
        if i == lit {
            return false;
        }
        (self.lit, self.again) = (i, None);
        let told = tap.is_none() && all.get(i).map(|b| &b.line) == all.get(lit).map(|b| &b.line);
        let only = !told && all.get(i).is_some_and(|b| b.twice);
        if let Some(now) = tap.filter(|_| only) {
            self.wait.guard_taps(now);
        }
        only
    }

    /// A key at `now`, the loop's clock. A panel that is closing takes only Esc and ^C, and an Enter
    /// then keeps it for longer.
    ///
    /// `came`: whether other keys came with it, closer than a person types. They are then part of a paste
    /// that the terminal did not mark. In a box its Enter is a line's end. Outside one it does nothing, and
    /// what a Tab or an arrow at its start moved goes back. A burst of only those is a key held down over a
    /// slow link, so it moves. An Enter of it starts the wait again, so one that is still held after it does
    /// not press either.
    pub fn key_at(&mut self, k: KeyEvent, now: u64, came: Came) {
        let enter = k.code == KeyCode::Enter;
        let lines = std::mem::take(&mut self.lines);
        let near = came != Came::Alone;
        if came != Came::After {
            self.burst = Some(Burst {
                view: self.view.clone(),
                lit: self.lit,
                at: self.boxes().map(Boxes::at),
                text: false,
            });
        }
        let text = self.text_key(k) || self.burst.as_ref().is_some_and(|b| b.text);
        if let Some(b) = &mut self.burst {
            b.text = text;
        }
        // only Tabs before an Enter are a person's on their way to a button, also beside a box, and so is
        // an Enter with no text on a list
        let alone = self.last.size() == Size::Alone;
        let list = self.lists();
        let boxed = !alone && self.types().is_some() && !(list && commands::looks(&self.draft, self.there()));
        let into_box = boxed && (text || self.lit == 0 && !list && self.view != View::Saved);
        if near && !self.quit && self.presses(k) && !into_box {
            self.again = None;
            self.unmoved();
            if self.wait.over() {
                self.say(
                    Level::Info,
                    "keys came all at once, as in a paste, so they did nothing: wait a second, then try again",
                );
            }
            return self.wait.start(now);
        }
        // an empty Compose gets no new line. An Enter held as the panel opens is read as Ctrl+J when it
        // came before the terminal was raw
        let ctrl_j = k.code == KeyCode::Char('j') && k.modifiers.contains(KeyModifiers::CONTROL);
        let line = ctrl_j || enter && (near || !k.modifiers.is_empty());
        if line && !self.quit && self.view == View::Compose && self.types().is_some() && self.draft.is_empty() {
            return self.wait.start(now);
        }
        if near && enter && !self.quit {
            if lines || self.wait.over() {
                self.paste("\n");
                self.lines = true;
            }
            return self.wait.start(now);
        }
        if near && text && !self.quit && !self.boxed() && !self.text_key(k) && moves(k) {
            return;
        }
        // a Tab in a paste goes on to the next box, and not from the last one to a button
        if near && text && !self.quit && k.code == KeyCode::Tab && self.types().is_some() {
            let (lit, at) = (self.lit, self.boxes().map(Boxes::at));
            self.key(k);
            self.last.lit = None;
            if !self.boxed() || self.lit != lit {
                self.lit = lit;
                if let (Some(at), Some(all)) = (at, self.boxes_mut()) {
                    all.pick(at);
                }
            }
            return;
        }
        if (enter || self.calls(k)) && !self.wait.takes_enter(now) {
            return;
        }
        if self.quit {
            return self.closing(k, now);
        }
        let into = self
            .types()
            .filter(|_| matches!(k.code, KeyCode::Char(_)) && !k.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT));
        let digit = self.calls(k);
        // in a paste it is text
        let opens = !near && self.opens(k);
        self.key(k);
        if opens {
            self.open_list();
        }
        if digit && matches!(self.view, View::Question { .. }) {
            // it may have lit a row that pays: held down, it must not press it too
            self.wait.start(now);
        }
        if enter {
            self.shuts(now);
        } else if into.is_some() && into == self.types() {
            self.typed();
        }
    }

    /// Whether `k` does what a button or a row says: Enter, and a letter where none is typed.
    pub fn presses(&self, k: KeyEvent) -> bool {
        k.code == KeyCode::Enter || self.text_key(k) && !self.boxed()
    }

    /// Whether `k` opens the list of commands, when no other key comes with it.
    pub fn opens(&self, k: KeyEvent) -> bool {
        let empty = self.view == View::Compose && self.types().is_some() && self.draft.is_empty();
        empty && k.code == KeyCode::Char('/') && self.text_key(k)
    }

    /// Whether `k` is part of a text. `j` and `k` held down move, where no letters go.
    fn text_key(&self, k: KeyEvent) -> bool {
        let ctrl = k.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        matches!(k.code, KeyCode::Char(_)) && !ctrl && (self.boxed() || !moves(k))
    }

    /// The burst has text or a line's end in it, so what its first keys moved goes back.
    fn unmoved(&mut self) {
        self.last.lit = None;
        let Some(b) = &mut self.burst else { return };
        b.text = true;
        if std::mem::discriminant(&b.view) != std::mem::discriminant(&self.view) {
            return;
        }
        (self.view, self.lit) = (b.view.clone(), b.lit);
        if let Some(at) = b.at
            && let Some(all) = self.boxes_mut()
        {
            all.pick(at);
        }
    }

    /// Whether `k` is a letter or a digit that starts a call on the screen it is on. Held down, it
    /// must not answer the next screen too, so it waits as Enter does.
    fn calls(&self, k: KeyEvent) -> bool {
        match self.view {
            View::Question { .. } => matches!(k.code, KeyCode::Char('1'..='9')),
            View::ExplainAsk { .. } => matches!(k.code, KeyCode::Char('1'..='4')),
            _ => false,
        }
    }

    /// Whether the cursor is in a box that takes text, also when something covers it. "For" is a row of
    /// buttons among the boxes.
    fn boxed(&self) -> bool {
        match self.view {
            View::Compose | View::Input { .. } | View::Saved => true,
            View::Fill | View::Change | View::Name => !self.on_whom() && self.boxes().is_some_and(|b| b.on().is_some()),
            _ => false,
        }
    }

    /// The box on screen that takes text, by its view.
    fn types(&self) -> Option<std::mem::Discriminant<View>> {
        let covered = self.tiny || self.help.is_some() || self.again.is_some();
        (self.boxed() && !covered).then(|| std::mem::discriminant(&self.view))
    }

    /// Text went into the box on screen: its Enter is meant for it.
    fn typed(&mut self) {
        self.wait.typed(self.shown());
    }

    /// A key or a tapped one on a panel that is closing. Esc or ^C while the text still waits to go to
    /// the pane: it does not go, and the view it came from stays. With no text the panel goes at once.
    fn closing(&mut self, k: KeyEvent, now: u64) {
        let ctrl_c = k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL);
        if k.code != KeyCode::Esc && !ctrl_c {
            return;
        }
        let says = match (&self.action, &self.opens) {
            (Some(_), _) => "stopped: nothing went to the pane",
            (_, Some(_)) => "stopped: nothing was opened",
            _ => return self.wait.end(),
        };
        self.stays(now);
        self.say(Level::Info, says);
    }

    /// The action is not done, and the view it came from stays.
    fn stays(&mut self, now: u64) {
        (self.quit, self.action, self.opens, self.sent_basket) = (false, None, None, None);
        // the Enter that sent the text may still be held
        self.wait.start(now);
    }

    /// Hands the action of a panel that leaves to cockpit-panel, true once it has it. When a file
    /// can't be written the panel stays, so its text and the draft in Compose are lost with neither.
    pub fn hands_over(&mut self, to: Option<&Path>, now: u64) -> bool {
        let done = match to {
            Some(f) => super::action::hand_over(self, f).map_err(|e| e.to_string()),
            None => Err("COCKPIT_ACTION is unset".into()),
        };
        if let Err(why) = &done {
            self.stays(now);
            self.say(
                Level::Error,
                format!("nothing went to the pane, as its files could not be written: {why}"),
            );
        }
        done.is_ok()
    }

    /// After an Enter or a tap at `now` that may have closed the panel, or opened a popup over it.
    fn shuts(&mut self, now: u64) {
        if std::mem::take(&mut self.popped) {
            // one that is held, or tapped twice, opens one popup
            self.wait.start(now);
            self.wait.guard_taps(now);
        }
        if self.quit {
            self.wait.start(now);
            if self.action.is_some() {
                self.say(Level::Info, "putting it in the pane, esc stops it");
            } else if let Some(p) = &self.opens {
                self.say(Level::Info, format!("opening {}, esc stops it", p.called()));
            }
        }
    }

    /// Whether a panel that is closing ends now. After an Enter it stays until the wait is over, and
    /// its action is done only then, so a panel killed before that keeps its text.
    pub fn leaves(&self) -> bool {
        self.quit && self.wait.over()
    }

    fn shown(&self) -> Seen {
        let scrolled = match self.view {
            View::Question { scroll, .. } => Some(scroll.is_some()),
            _ => None,
        };
        Seen {
            view: std::mem::discriminant(&self.view),
            question: scrolled.zip(self.run.as_ref()).map(|(s, r)| (r.qstack.len(), s)),
            // a double tap never answers the question its first tap asked, also one asked anew on its screen
            asked: (self.again().is_some() || matches!(self.view, View::Taken { .. } | View::Ask { .. })).then_some(self.asks),
            acts: self.acts,
            shows: self.shows,
            help: self.help.is_some(),
            tiny: self.tiny,
            tablet: self.tablet,
            last: self.last.size(),
            list: self.lists(),
        }
    }

    /// The rows to ask of tmux before the next frame, which needs `needs` of them at `w` columns. A new screen
    /// gets its own height. The same one only grows, so what is under it stays while you type, and while Claude
    /// works the panel keeps the height it has.
    ///
    /// tmux gives a click to the pane it finds under the mouse, so nothing changes while a button is down, and the
    /// panel gets no lower as long as a second press of the same click can come.
    pub fn grows(&mut self, needs: usize, w: u16, ms: u64) -> Option<usize> {
        let mut now = self.shown();
        // the help card, a screen too small, a cost line that says more and the commands are no other screen
        (now.help, now.tiny, now.acts, now.shows, now.list) = (false, false, 0, 0, false);
        now.question = now.question.map(|(n, _)| (n, false));
        let had = self.asked_rows.as_ref().filter(|(_, at, _)| *at == w);
        let rows = match had {
            Some((_, _, rows)) if self.view == View::Busy => *rows,
            Some((screen, _, rows)) if *screen == now => needs.max(*rows),
            _ => needs,
        };
        let lower = had.is_some_and(|(_, _, had)| *had > rows);
        if self.press == Press::Down || lower && self.press.again_until().is_some_and(|t| ms < t) {
            return None;
        }
        let new = had.is_none_or(|(_, _, had)| *had != rows);
        self.asked_rows = Some((now, w, rows));
        new.then_some(rows)
    }

    /// Called after each frame is drawn: a view that differs from the last
    /// frame's starts the tap guard, and the wait for an Enter unless text typed into
    /// its box made the difference.
    pub fn frame(&mut self, now: u64) {
        self.wait.frame(self.shown(), now, self.first_guard);
        let rows = self.lists().then(|| {
            let mut h = DefaultHasher::new();
            self.found.as_ref().map(List::found).hash(&mut h);
            for r in self.commands().map_or(vec![], |x| x.1) {
                if let Row::Command(c) = r { c.name } else { "" }.hash(&mut h);
            }
            h.finish()
        });
        self.wait.list(rows, now);
        // the "too small" card and the help overlay are drawn in the body's place (#1269)
        if matches!(self.view, View::Answer { .. })
            && self.run.as_ref().is_some_and(|r| r.flow == Flow::Explain)
            && !self.tiny
            && self.help.is_none()
            && let Some(Err(e)) = self.changes.as_mut().and_then(|l| l.drawn(self.listed.take()))
        {
            crate::out::err_line(format_args!("cockpit-tui: what changed: last seen not saved: {e}"));
        }
    }

    /// The event loop wakes every 100 ms rather than wait for a key: a call is
    /// out or its envelope is being built (#1354) or waits for its list (#1633),
    /// or an Explain's list is still being collected, so it is drawn when it lands
    /// even while the user reads the answer and presses nothing (#1000).
    pub fn ticks(&self) -> bool {
        let explain = self.run.as_ref().is_some_and(|r| r.flow == Flow::Explain);
        let out = self.req.is_some() || self.building.is_some() || (self.pending && self.list_wait);
        let list = match self.view {
            View::Saved => &self.saved,
            View::Compose => &self.found,
            _ => &None,
        };
        let lists = list.as_ref().is_some_and(|l| l.waits);
        out || lists || (explain && self.changes.as_ref().is_some_and(Looks::waiting))
    }

    /// In how many ms the loop looks for the next read of what the agent does, whose times go on meanwhile.
    pub fn reads_again(&self) -> Option<u64> {
        let a = self.agents.as_ref()?;
        Some(if a.told().is_none() { 50 } else { 250 })
    }

    /// Starts collecting what changed for Explain in the pane's work folder (#1354),
    /// in a pane whose folder is this machine's: the repo block's rule.
    fn look_ahead(&mut self) {
        let dir = self.work_dir().to_string();
        let here = self.local && !dir.is_empty();
        if let Some(l) = self.changes.as_mut().filter(|_| here) {
            l.ahead(&dir);
        }
    }

    /// The list under an Explain's answer: a heading and its lines.
    pub fn changes_shown(&self) -> Option<(String, Vec<String>)> {
        let explain = self.run.as_ref().is_some_and(|r| r.flow == Flow::Explain);
        self.changes.as_ref().filter(|_| explain)?.shown()
    }

    /// The rows that the pane's last lines take at the width `w` with room for all. None on the screens that have
    /// no text of yours to finish.
    pub fn last_wants(&self, w: usize) -> usize {
        if !self.has_last() {
            return 0;
        }
        self.last.read(&self.cap.screen, self.session.is_some(), w);
        self.last.wants()
    }

    fn has_last(&self) -> bool {
        matches!(
            self.view,
            View::Compose | View::Input { .. } | View::Question { .. } | View::Result { .. }
        )
    }

    /// What the button under the lines alone goes back to.
    pub fn last_back(&self) -> &'static str {
        match self.view {
            View::Question { .. } => "Back to the question",
            View::Result { .. } => "Back to the prompt",
            _ => "Back to my text",
        }
    }

    /// Word `i` of the row is pressed. None: ^O.
    fn press_last(&mut self, i: Option<usize>) {
        match i {
            Some(i) => self.last.press(i),
            None => self.last.flip(),
        }
        self.last_on = Some(self.last_here());
        // one of the two is open at a time
        self.list = None;
    }

    /// The screen, and what was said on it.
    fn last_here(&self) -> (std::mem::Discriminant<View>, usize, u64) {
        let asked = self.run.as_ref().map_or(0, |r| r.qstack.len());
        (std::mem::discriminant(&self.view), asked, self.said)
    }

    /// Before a frame: the pane's lines give the screen back when there is something new on it.
    pub fn uncover(&mut self) {
        if self.last.covers() && self.last_on != Some(self.last_here()) {
            self.last.close();
        }
    }

    /// A key while the pane's lines have the screen. Nothing there pays or sends. False: it is for the view, which
    /// is back.
    fn alone_key(&mut self, k: KeyEvent) -> bool {
        let ctrl = k.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        match k.code {
            KeyCode::Enter | KeyCode::Esc => self.last.close(),
            KeyCode::Char('o') if ctrl => self.last.close(),
            // a letter goes on with the text
            KeyCode::Char(_) if !ctrl && self.boxed() => {
                self.last.close();
                return false;
            }
            KeyCode::Up | KeyCode::Down => self.last.scroll(k.code == KeyCode::Up, 1),
            KeyCode::PageUp | KeyCode::PageDown => self.last.scroll(k.code == KeyCode::PageUp, self.last.page()),
            _ => {}
        }
        true
    }

    /// A key for the row of the pane's last lines: ^O on every screen that has it, and those that go to its
    /// words, which come after the last button. False: it is for the view.
    ///
    /// While a word is lit only that word says what a key does, as the drawing does: a frame without the row takes
    /// the light off it ([`Last::gone`]). So no Enter reaches a button that is not shown as lit.
    fn last_key(&mut self, k: KeyEvent) -> bool {
        if self.last.size() == Size::Alone {
            return self.alone_key(k);
        }
        // for a finger the lines open also where the row has no room
        let o = k.code == KeyCode::Char('o') && k.modifiers.contains(KeyModifiers::CONTROL);
        let there = !self.last.at.get().is_empty() || o && self.tablet && self.has_last() && self.last.total() > 0;
        if self.last.lit.is_none() && !there {
            return false;
        }
        let words = self.last.words().len();
        // the rows of a question are one stop
        let stops = match self.view {
            View::Question { .. } => 1,
            _ => self.buttons(&self.view).len().max(1),
        };
        match (self.last.lit, k.code) {
            _ if o => self.press_last(None),
            (None, KeyCode::Tab | KeyCode::BackTab) if words == 0 => return false,
            // the first button is the lit one again when the row goes
            (None, KeyCode::Tab) if self.lit + 1 >= stops => (self.lit, self.last.lit) = (0, Some(0)),
            (None, KeyCode::BackTab) if self.lit == 0 => self.last.lit = Some(words - 1),
            (Some(i), KeyCode::Tab | KeyCode::Right) if i + 1 < words => self.last.lit = Some(i + 1),
            (Some(_), KeyCode::Tab | KeyCode::Right) => self.last.lit = None,
            (Some(0), KeyCode::BackTab | KeyCode::Left) => (self.lit, self.last.lit) = (stops - 1, None),
            (Some(i), KeyCode::BackTab | KeyCode::Left) => self.last.lit = Some(i - 1),
            (Some(i), KeyCode::Enter) if k.modifiers.is_empty() => self.press_last(Some(i)),
            (Some(_), KeyCode::PageUp | KeyCode::PageDown) => self.last.scroll(k.code == KeyCode::PageUp, self.last.page()),
            // [`App::lights`] asks whether a word was lit
            (Some(_), KeyCode::Char('1'..='9')) if matches!(self.view, View::Question { .. }) => return false,
            (None, _) => return false,
            // these go on with the text, move, or go back
            (_, KeyCode::Char(_)) if self.boxed() && !k.modifiers.contains(KeyModifiers::ALT) => return self.unlit(),
            (_, KeyCode::Backspace | KeyCode::Delete) if self.boxed() => return self.unlit(),
            (_, KeyCode::Up | KeyCode::Down | KeyCode::Home | KeyCode::End | KeyCode::Esc) => return self.unlit(),
            _ => {}
        }
        true
    }

    /// The word is no longer lit, and the key is for the view.
    fn unlit(&mut self) -> bool {
        self.last.lit = None;
        false
    }

    /// The wheel at `at`: over the pane's last lines it scrolls them.
    pub fn wheel_at(&mut self, at: (u16, u16), up: bool) {
        if self.last.at.get().contains(at.into()) && self.help.is_none() {
            return self.last.scroll(up, 1);
        }
        self.wheel(up);
    }

    /// The wheel or a swipe scrolls what is longer than the window and does nothing else: no
    /// selection, box or light moves, and no question is answered.
    pub fn wheel(&mut self, up: bool) {
        let code = if up { KeyCode::Up } else { KeyCode::Down };
        if self.tiny {
            return;
        }
        if let Some(top) = self.help {
            return self.help = self.scrolled(code, top);
        }
        self.slide(code);
    }

    /// Scrolls the text on screen by `code`, and leaves what is picked.
    fn slide(&mut self, code: KeyCode) {
        // a list that hides one row draws the same as at its top, so what was scrolled counts and not what was drawn
        let from = self.window_at().unwrap_or(self.top.get());
        let Some(top) = self.scrolled(code, from).filter(|_| self.bottom > 0) else {
            return;
        };
        self.window(top);
    }

    /// Puts the first line on screen at `top`, wherever the picked row is.
    fn window(&mut self, top: usize) {
        match &mut self.view {
            View::Result { scroll, .. }
            | View::Answer { scroll, .. }
            | View::Ask { scroll, .. }
            | View::Delete { scroll, .. }
            | View::Entry { scroll } => *scroll = top,
            View::Question { scroll, .. } | View::Reuse { scroll, .. } => *scroll = Some(top),
            v => self.wheeled = Some((std::mem::discriminant(v), top)),
        }
    }

    /// The first line on screen where the wheel, a tap or a page key left it. None, the window follows
    /// the picked row.
    pub fn window_at(&self) -> Option<usize> {
        match self.view {
            View::Question { scroll, .. } | View::Reuse { scroll, .. } => scroll,
            _ => self.wheeled.filter(|w| w.0 == std::mem::discriminant(&self.view)).map(|w| w.1),
        }
    }

    /// Ends what the wheel did: the window follows what is picked again.
    fn unwheel(&mut self) {
        self.wheeled = None;
    }

    /// The one rule for what acts on the picked row (#3176): it does so only when the last frame had all of
    /// that row. Else it is shown, true, and nothing more happens.
    fn shows_picked(&mut self, k: &KeyEvent) -> bool {
        if self.seen.get() || !self.on_picked(k) {
            return false;
        }
        self.follow();
        true
    }

    /// Shows the picked row whole. As on a new screen, what comes too fast after it is not taken.
    fn follow(&mut self) {
        self.unwheel();
        if let View::Question { scroll, .. } | View::Reuse { scroll, .. } = &mut self.view {
            *scroll = None;
        }
        self.shows += 1;
    }

    /// Whether `k` acts on the picked row. A key not named here does, so a new one is safe by itself.
    fn on_picked(&self, k: &KeyEvent) -> bool {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        // Enter in one of these boxes, or on a button under it, acts on no row
        let typed = !self.lists()
            && matches!(
                self.view,
                View::Compose | View::Input { .. } | View::Fill | View::Change | View::Name
            );
        if self.help.is_some() || typed || self.last.lit.is_some() || self.last.size() == Size::Alone {
            return false;
        }
        match (&self.view, k.code) {
            // these move, go back or read
            (_, KeyCode::Up | KeyCode::Down | KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::BackTab) => false,
            (_, KeyCode::PageUp | KeyCode::PageDown | KeyCode::Home | KeyCode::End | KeyCode::Esc | KeyCode::F(_)) => false,
            (_, KeyCode::Char('c' | 'o')) if ctrl => false,
            // all else is for the search. Elsewhere a digit names its own row
            (View::Saved | View::Waiting { .. }, c) => c == KeyCode::Enter,
            (View::Compose, c) => c == KeyCode::Enter && self.act_lit() == Some(Do::Open),
            (_, KeyCode::Char('j' | 'k' | '?' | '1'..='9')) if !ctrl => false,
            // about all of them, or none
            (View::Basket { .. }, KeyCode::Enter) => self.act_lit() == Some(Do::TakeOut),
            (View::Reuse { .. }, KeyCode::Enter) => self.act_lit() == Some(Do::Correct),
            _ => true,
        }
    }

    /// Queues `text` for the event loop, which copies it and says so.
    /// Cleaned like a paste: an ESC copied out would be a keystroke wherever it lands.
    fn copy_out(&mut self, text: &str) {
        let text = sanitize(text);
        if text.is_empty() {
            return self.say(Level::Info, "nothing to copy here");
        }
        self.copy = Some(text);
    }

    /// The text of the box on screen, its cursor and what is marked in it.
    pub fn marked_text(&self) -> Option<(&str, usize, Range<usize>)> {
        let (view, r) = self.mark.clone()?;
        let (text, cur) = self.typing().filter(|_| view == std::mem::discriminant(&self.view))?;
        text.get(r.clone()).map(|_| (text, cur, r))
    }

    /// The text of the box with the cursor, and its cursor.
    fn typing(&self) -> Option<(&str, usize)> {
        match &self.view {
            View::Compose => Some((&self.draft, self.cur)),
            View::Input { text, cur, .. } => Some((text, *cur)),
            View::Saved => self.saved.as_ref().map(List::find),
            _ if self.on_whom() => None,
            _ => {
                let b = self.boxes()?;
                b.all.get(b.on()?).map(|l| (l.text.as_str(), l.cur))
            }
        }
    }

    /// Where the last frame drew the box with the cursor.
    pub fn box_at(&self) -> Option<BoxAt> {
        let on = self.boxes().map_or(Some(0), Boxes::on)?;
        self.boxes_at.borrow().iter().find(|b| b.i == on).copied()
    }

    /// The offset in the box at `at`. Above or under its rows on screen it is in the next one there.
    /// `bare`, the last frame drew that box with no cursor.
    fn letter_at(&self, at: (u16, u16), bare: bool) -> Option<usize> {
        let (b, (text, cur)) = (self.box_at()?, self.typing()?);
        let row = match at.1 {
            y if y < b.on.y => b.first - usize::from(b.above),
            y if y >= b.on.bottom() => b.first + usize::from(b.on.height) - usize::from(!b.below),
            y => b.first + usize::from(y - b.on.y),
        };
        let col = usize::from(at.0.saturating_sub(b.on.x));
        Some(super::view::under(text, (!bare).then_some(cur), b.on.width.into(), (row, col)))
    }

    /// The left button went down at `at`: in the box a drag from there marks, and the release puts the cursor.
    pub fn box_pressed(&mut self, at: (u16, u16)) -> bool {
        let there = |b: &&BoxAt| b.on.contains(at.into()) && !self.quit;
        let Some(b) = self.boxes_at.borrow().iter().find(there).copied() else {
            return false;
        };
        let mut bare = false;
        if let Some(all) = self.boxes_mut().filter(|all| all.on() != Some(b.i)) {
            all.pick(b.i);
            // one at the end moves no letter, but a last word that has no room for it goes to the next row
            all.with(|l| {
                l.cur = l.text.len();
                0
            });
            self.lit = 0;
            bare = true;
            // the box stays under the mouse
            self.window(self.top.get());
        }
        let Some(i) = self.letter_at(at, bare) else { return false };
        (self.again, self.mark, self.undo, self.last.lit) = (None, None, None, None);
        // a button gives the box the keys back
        self.in_box(|_, _, _, _| 0);
        self.drag = Some(Drag {
            screen: self.shown(),
            on: b.on,
            tap: None,
            from: at,
            to: None,
            text: String::new(),
            letter: Some(i),
            far: false,
        });
        true
    }

    /// The left button went down at `at`, over what `tap` says. In the text it waits for the release, as
    /// it may become a drag. A button acts at once.
    pub fn pressed(&mut self, at: (u16, u16), tap: Option<Tap>, now: u64) {
        (self.mark, self.drag) = (None, None);
        let on = self.text_at.get();
        if (on.y..on.bottom()).contains(&at.1) {
            self.drag = Some(Drag {
                screen: self.shown(),
                on,
                tap: tap.filter(|_| self.wait.press(now, false)),
                from: at,
                to: None,
                text: String::new(),
                letter: None,
                far: false,
            });
        } else if let Some(t) = tap {
            self.tap(t, now);
        }
    }

    /// The mouse moved to `at` with the button down. One column along a row is a click that slipped:
    /// in a box it marks the letter it came to, and copies nothing.
    pub fn dragged(&mut self, at: (u16, u16)) {
        let Some(d) = &self.drag else { return };
        let far = at.1 != d.from.1 || at.0.abs_diff(d.from.0) > 1;
        let moved = match d.letter {
            Some(from) => self.letter_at(at, false).is_some_and(|i| i != from),
            None => far,
        };
        if let Some(d) = self.drag.as_mut().filter(|d| moved || d.to.is_some()) {
            d.far |= far;
            d.to = Some(at.1.clamp(d.on.y, d.on.bottom() - 1));
            if let Some(from) = d.letter {
                self.mark_to(from, at);
            }
        }
    }

    /// Marks the box from the letter at `from` to the one at `at`, both in it. Past an edge of what is on
    /// screen the window moves by a row.
    fn mark_to(&mut self, from: usize, at: (u16, u16)) {
        let Some((i, b)) = self.letter_at(at, false).zip(self.box_at()) else {
            return;
        };
        let Some((text, _)) = self.typing() else { return };
        let r = from.min(i)..next(text, from.max(i));
        // past the end of the text there is nothing to mark
        self.mark = (!r.is_empty()).then(|| (std::mem::discriminant(&self.view), r));
        let top = self.top.get();
        if b.above && at.1 < b.on.y {
            self.window(top.saturating_sub(1));
        } else if b.below && at.1 >= b.on.bottom() {
            self.window((top + 1).min(self.bottom));
        }
    }

    /// The rows that a drag marks, while the screen it began on is there and its text is where it was: they
    /// are rows of that layout, and a smaller window may not have them.
    pub fn marked(&self) -> Option<std::ops::RangeInclusive<u16>> {
        let same = |d: &&Drag| d.letter.is_none() && d.screen == self.shown() && d.on == self.text_at.get();
        let d = self.drag.as_ref().filter(same)?;
        let to = d.to?;
        Some(d.from.1.min(to)..=d.from.1.max(to))
    }

    /// Keeps `text`, what the marked rows were just drawn with, for the end of the drag.
    pub fn mark(&mut self, text: String) {
        if let Some(d) = &mut self.drag {
            d.text = text;
        }
    }

    /// The button is up at `now`: the marked rows are copied, or it was a click.
    pub fn released(&mut self, now: u64) {
        let rows = self.marked().is_some();
        let Some(d) = self.drag.take().filter(|d| d.screen == self.shown()) else {
            return;
        };
        if let Some(from) = d.letter {
            let mut to = from;
            if let Some((text, _, r)) = self.marked_text() {
                // at the end that the mouse was on
                to = if r.start < from { r.start } else { r.end };
                if d.far {
                    self.copy = Some(text[r].to_string());
                }
            }
            self.unwheel();
            self.in_box(|_, cur, _, _| {
                *cur = to;
                0
            });
        } else if d.to.is_some() {
            self.copy = Some(d.text).filter(|t| rows && !t.is_empty());
        } else if let Some(t) = d.tap.filter(|_| d.on == self.text_at.get()) {
            self.tap(t, now);
        }
    }

    /// What became of the text [`App::copy_out`] or a drag queued.
    pub fn copied(&mut self, text: &str, how: Result<String, String>) {
        match how {
            Err(why) => self.say(Level::Error, why),
            Ok(note) if self.termux && text.len() > COPY_TERMUX => {
                self.say(Level::Warn, format!("{note}; Termux may cut it near 8 KB"));
            }
            Ok(note) => self.say(Level::Info, note),
        }
    }

    /// A note belongs to the view it was said on: a move to another view
    /// drops it, unless the move itself said something.
    fn settle(&mut self, was: std::mem::Discriminant<View>, said: u64) {
        // text that comes back or is pasted later opens no list
        self.list = self.list.filter(|_| self.view == View::Compose && !self.draft.is_empty());
        self.look_in_earlier();
        if std::mem::discriminant(&self.view) != was {
            self.lit = self.first_lit();
            self.last.lit = None;
            if self.said == said {
                self.note = None;
            }
        }
    }

    /// The lit button of a screen that comes up. While a call is out none is: an Enter must not end it.
    fn first_lit(&self) -> usize {
        match self.view {
            View::Busy | View::Error { cure: Cure::Words, .. } => 1,
            // the button that opens the words left in the picked change
            View::Reuse { sel, .. } => usize::from(self.left_in(sel)),
            _ => self.boxes().map_or(0, Boxes::lit),
        }
    }

    pub fn say(&mut self, level: Level, text: impl Into<String>) {
        self.note = Some(Note { level, text: text.into() });
        self.said += 1;
    }

    /// Asks before the next key goes on. It takes the note's place, so its words are on screen for
    /// as long as it can be answered. Set the view it is asked in first. Under the "too small" card
    /// nobody can read it, so none is asked.
    fn ask_first(&mut self, about: About, words: String) {
        if self.tiny {
            return;
        }
        self.note = None;
        self.asks += 1;
        self.again = Some(Again::new(about, words, &self.view));
    }

    /// The question on screen, which the next key answers.
    pub fn again(&self) -> Option<&Again> {
        self.again.as_ref().filter(|q| q.here(&self.view))
    }

    /// The MAX_DRAFT cap's note, or none when nothing was turned away.
    fn cap_note(&mut self, dropped: usize) {
        if dropped > 0 {
            self.say(Level::Warn, format!("the box holds {MAX_DRAFT} characters: {dropped} left out"));
        } else {
            self.note = None;
        }
    }

    fn handle(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        // what a person typed is kept (#2900, #2970), so it never asks
        if ctrl && k.code == KeyCode::Char('c') {
            return self.exit();
        }
        if let Some(q) = self.again.take().filter(|q| q.here(&self.view)) {
            if let Some(about) = q.answer(k) {
                self.go_on(about);
            }
            return;
        }
        if let Some(top) = self.help.take() {
            self.help = self.scrolled(k.code, top);
            return;
        }
        // esc acts as on the view under the card, and loses nothing;
        // a key whose effect nobody can see is dropped
        if self.tiny && k.code != KeyCode::Esc {
            return;
        }
        let boxed = matches!(
            self.view,
            View::Compose | View::Input { .. } | View::Saved | View::Fill | View::Change | View::Name
        );
        // `?` is text in a box, so F1 opens the overlay everywhere
        if k.code == KeyCode::F(1) || (!boxed && k.code == KeyCode::Char('?')) {
            self.help = Some(0);
            return;
        }
        if self.last_key(k) {
            return;
        }
        let marked = self.marked_text().map(|m| m.2).filter(|_| boxed);
        self.mark = None;
        let puts = boxed && self.puts(k, ctrl);
        if !puts && k.code != KeyCode::Backspace {
            self.undo = None;
        }
        if boxed && ctrl && k.code == KeyCode::Char('u') {
            return self.clear_box(k);
        }
        if let Some(r) = marked {
            match k.code {
                KeyCode::Backspace | KeyCode::Delete => return self.cut_marked(r),
                KeyCode::Char('w') if ctrl => return self.cut_marked(r),
                // what is typed takes its place, and a key that sends or moves leaves it
                _ if puts => self.cut_marked(r),
                _ => {}
            }
        }
        if boxed && ctrl && k.code == KeyCode::Char('z') {
            return self.bring_back();
        }
        // the views that own text are moved out, never cloned: each handler puts its view back
        match &self.view {
            View::Compose => self.compose_key(k, ctrl),
            View::Kinds { sel } => self.kinds_key(k, *sel),
            View::More { .. } => self.more_key(k),
            View::Basket { sel } => self.basket_key(k, *sel),
            View::Saved => self.saved_key(k, ctrl),
            View::Entry { scroll } => self.entry_key(k, *scroll),
            View::Doing => match k.code {
                KeyCode::Esc => self.view = View::Compose,
                KeyCode::Enter => self.row_key(k.code, View::Doing),
                c => self.slide(c),
            },
            View::Waiting { sel } => self.waiting_key(k.code, *sel),
            View::Reuse { sel, .. } if ctrl && k.code == KeyCode::Char('z') => self.reopen_change(*sel),
            View::Reuse { sel, scroll } => self.reuse_key(k, *sel, *scroll),
            View::Fill | View::Change | View::Name => self.box_key(k, ctrl),
            View::Words { from, to, .. } => self.words_key(k, *from, *to),
            View::Taken { .. } | View::Delete { .. } => match k.code {
                KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right | KeyCode::Enter => {
                    self.note = None;
                    self.row_key(k.code, self.view.clone());
                }
                KeyCode::Esc if matches!(self.view, View::Delete { .. }) => self.keep_saved(),
                KeyCode::Esc => self.view = View::Name,
                c => self.slide(c),
            },
            View::Busy | View::Error { .. } => match k.code {
                KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right | KeyCode::Enter => {
                    self.row_key(k.code, self.view.clone());
                }
                KeyCode::Esc if self.view == View::Busy => self.cancel(),
                KeyCode::Esc => self.no_answer(),
                _ => {}
            },
            View::Question { sel, scroll } => self.question_key(k, *sel, *scroll),
            View::ExplainAsk { sel } => self.explain_ask_key(k, *sel),
            View::Answer { scroll } => self.answer_key(k, *scroll),
            View::Ask { .. } => self.ask_key(k),
            View::Input { .. } | View::Result { .. } | View::Steps { .. } => match std::mem::replace(&mut self.view, View::Busy) {
                View::Input { kind, text, cur, back } => self.input_key(k, ctrl, kind, text, cur, *back),
                View::Result { text, scroll, label } => self.result_key(k, text, scroll, label),
                View::Steps { label, items, sel, done } => self.steps_key(k, label, items, sel, done),
                _ => unreachable!("matched above"),
            },
        }
        self.keep_undo();
    }

    /// Whether `k` puts something into the box: [`edit`] says so. A bare Enter presses the lit button.
    fn puts(&self, k: KeyEvent, ctrl: bool) -> bool {
        let mut text = String::new();
        edit(&mut text, &mut 0, k, ctrl, self.view == View::Compose);
        !text.is_empty() && (k.code != KeyCode::Enter || !k.modifiers.is_empty())
    }

    /// Whether marked text was just deleted here, and [`App::undo`] is still on offer.
    pub fn undoes(&self) -> bool {
        self.undo == Some(std::mem::discriminant(&self.view))
    }

    /// Typing drops a note, but not the one that tells how the deleted text comes back.
    fn keep_undo(&mut self) {
        if self.undoes() && self.note.is_none() {
            self.say(Level::Info, "deleted, ^Z brings it back");
        }
    }

    /// A yes to what was asked.
    fn go_on(&mut self, about: About) {
        match about {
            About::Static | About::Secret if self.view == View::Name => self.save_named(Some(&about)),
            // each of these is asked on one screen alone
            About::Static | About::Secret | About::Replace(_) => {}
        }
    }

    /// Runs `f` on the text and the cursor of the box on screen, on whether it takes more than one line, and on
    /// what was cleared in it. `None` where no box takes text.
    fn in_box(&mut self, f: impl FnOnce(&mut String, &mut usize, bool, &mut Cleared) -> usize) -> Option<usize> {
        if self.on_whom() {
            return None;
        }
        let own = self.cleared_of();
        match &mut self.view {
            View::Compose => {
                self.lit = 0;
                let kept = self.cleared.entry(own).or_default();
                Some(f(&mut self.draft, &mut self.cur, true, kept))
            }
            View::Input { text, cur, .. } => Some(f(text, cur, false, self.cleared.entry(own).or_default())),
            View::Saved => {
                self.lit = 0;
                // a search is typed again, so it is not kept
                let find = self.saved.as_mut()?;
                Some(find.typed(|text, cur| f(text, cur, false, &mut vec![])))
            }
            _ => Some(self.boxes_mut()?.with(|l| f(&mut l.text, &mut l.cur, false, &mut l.cleared))),
        }
    }

    /// The box in [`App::cleared`]: a one-line box by what it asks, or Compose.
    fn cleared_of(&self) -> Option<(InputKind, String)> {
        match self.view {
            View::Input { kind, .. } => Some((kind, self.about(kind))),
            _ => None,
        }
    }

    /// Whether `^Z` has something for the box on screen.
    pub fn brings_back(&self) -> bool {
        let own = match self.view {
            View::Compose | View::Input { .. } => self.cleared.get(&self.cleared_of()),
            _ => self.boxes().and_then(|b| Some(&b.all[b.on()?].cleared)),
        };
        own.is_some_and(|c| !c.is_empty())
    }

    /// `^U`, which [`edit`] does.
    fn clear_box(&mut self, k: KeyEvent) {
        self.cut("cleared", |text, cur, multi| {
            let was = text.clone();
            edit(text, cur, k, true, multi);
            was
        });
    }

    fn cut_marked(&mut self, r: Range<usize>) {
        self.cut("deleted", |text, cur, _| {
            *cur = r.start;
            text.drain(r).collect()
        });
        self.undo = self.brings_back().then(|| std::mem::discriminant(&self.view));
    }

    /// Runs `f`, which takes text out of the box on screen and returns it. The box keeps it for `^Z` (#3251).
    fn cut(&mut self, what: &str, f: impl FnOnce(&mut String, &mut usize, bool) -> String) {
        let (out, mut held) = (self.out, false);
        self.in_box(|text, cur, multi, kept| {
            let was = f(text, cur, multi);
            held = !was.is_empty();
            if held {
                kept.push((was, out));
            }
            0
        });
        self.note = None;
        if !held || self.view == View::Saved {
            return;
        }
        if self.view == View::Compose && self.draft.is_empty() {
            // the kind goes with the text it was for
            self.out = usual(&self.cap);
        }
        self.say(Level::Info, format!("{what}, ^Z brings it back"));
    }

    /// `^Z`: what was cleared last in this box goes in at its cursor, whole or not at all. An empty box has
    /// room for it, as it held it before.
    fn bring_back(&mut self) {
        let (mut alone, mut fits, mut back) = (false, true, None);
        self.in_box(|text, cur, _, kept| {
            let Some((was, _)) = kept.last() else { return 0 };
            alone = text.is_empty();
            fits = alone || text.chars().count() + was.chars().count() <= MAX_DRAFT;
            if fits {
                insert(text, cur, was);
                back = kept.pop();
            }
            0
        });
        if let Some((_, out)) = back {
            self.note = None;
            // a kind picked since stays
            if alone && self.view == View::Compose && self.out == usual(&self.cap) {
                self.out = out;
            }
        }
        if !fits {
            let why = format!("no room to bring it back: the box holds {MAX_DRAFT} characters");
            self.say(Level::Warn, why);
        }
    }

    /// A bracketed paste: the Compose box takes it whole, a one-line box joins
    /// its lines with spaces. Anywhere else it is dropped, never read as keys.
    pub fn paste(&mut self, s: &str) {
        self.again = None;
        self.unwheel();
        if self.tiny || self.quit {
            return;
        }
        // the keys card would hide where it goes
        self.help = None;
        if let Some((.., r)) = self.marked_text().filter(|_| !pasted(s, false).is_empty()) {
            self.cut_marked(r);
        }
        (self.mark, self.last.lit) = (None, None);
        if self.last.size() == Size::Alone {
            self.last.close();
        }
        let Some(dropped) = self.in_box(|text, cur, multi, _| put(text, cur, &pasted(s, multi))) else {
            return;
        };
        self.cap_note(dropped);
        self.keep_undo();
        self.typed();
        self.look_in_earlier();
    }

    /// The last frame's body rows and line count, so a stored offset is always
    /// one the screen can show: Up at the end moves at once.
    pub fn fit(&mut self, total: usize, room: usize) {
        self.room = room;
        self.bottom = total.saturating_sub(room);
        if let Some(top) = &mut self.help {
            return *top = (*top).min(self.bottom);
        }
        if let View::Answer { scroll: s @ usize::MAX } = &mut self.view {
            *s = self.top.get();
        }
        if let View::Result { scroll, .. }
        | View::Answer { scroll, .. }
        | View::Ask { scroll, .. }
        | View::Delete { scroll, .. }
        | View::Entry { scroll } = &mut self.view
        {
            *scroll = (*scroll).min(self.bottom);
        }
        // a resize that fits it all unpins: nothing is left to read from the start
        if let View::Question { scroll: s @ Some(_), .. } | View::Reuse { scroll: s @ Some(_), .. } = &mut self.view {
            *s = s.map(|s| s.min(self.bottom)).filter(|_| self.bottom > 0);
        }
    }

    /// The form that a window of `w` columns and `h` rows gets. A phone with its keyboard up has no room for the
    /// tablet's, and the small one works there.
    pub fn form(&mut self, (w, h): (u16, u16)) {
        self.tablet = self.touch && w >= TABLET_MIN_W && h >= TABLET_MIN_H;
    }

    /// The last frame's size against the floor. The card hides the overlay, so it
    /// closes: the card's esc must go back, not close what nobody can see. So does a question:
    /// nobody can read it there, and it stays closed when the window grows back.
    pub fn shrunk(&mut self, tiny: bool) {
        self.tiny = tiny;
        if tiny {
            self.help = None;
            self.again = None;
        }
    }

    /// The offset after a scroll key, or `None` for any other key.
    fn scrolled(&self, code: KeyCode, scroll: usize) -> Option<usize> {
        crate::chrome::scroll(code, scroll, self.bottom, self.room)
    }

    /// Out with no action, the call killed: a hangup, or a loop that broke.
    pub fn stop(&mut self) {
        self.action = None;
        self.exit();
    }

    /// What the panel says of itself on its pane's border and the board's row (#3062, `@cockpit_panel`).
    pub fn sign(&self) -> &'static str {
        // More says what the screen it is for says
        let mut view = &self.view;
        while let View::More { back, .. } = view {
            view = back;
        }
        match view {
            _ if self.req.is_some() || self.building.is_some() => "running",
            View::Error { .. } => "error",
            View::Question { .. } => "asks",
            View::Result { .. } | View::Answer { .. } | View::Steps { .. } | View::Reuse { .. } => "done",
            View::Change | View::Name | View::Taken { .. } | View::Delete { .. } | View::Words { .. } => "done",
            _ => "open",
        }
    }

    /// The pane this panel is for has closed (#3062): with nothing to lose the panel goes too, so its
    /// window can close. Else it stays, and refuses each send ([`App::stays_closed`]).
    pub fn pane_closed(&mut self) {
        let empty = matches!(self.view, View::Compose | View::Kinds { .. }) && held(self).names().is_empty();
        if empty && self.req.is_none() {
            return self.exit();
        }
        self.closed = true;
        self.say(Level::Warn, CLOSED);
    }

    fn exit(&mut self) {
        if let Some(mut r) = self.req.take() {
            r.cancel();
        }
        self.quit = true;
        self.wait.end();
    }

    /// Why putting `text` in the pane asks first, or sending it. A paste is only bracketed when the program
    /// asked for it, so one of several lines into anything else can run line one. A send of several asks
    /// in every pane but Claude's. An open menu is cockpit-panel's to test, as it pastes (#3198): the
    /// screen this panel read is from its opening.
    fn asks_first(&self, text: &str, send: bool) -> Option<String> {
        let n = lines_of(text);
        let asks = line_hazard(n, &self.cap.cmd) || send && n > 1 && !self.on_claude();
        asks.then(|| self.runs_lines())
    }

    /// What the program in front does with a text of several lines, as far as the panel can know.
    fn runs_lines(&self) -> String {
        let cmd = &self.cap.cmd;
        if is_shell(cmd) {
            format!("{cmd} runs each line at once")
        } else {
            format!("{cmd} may run each line at once")
        }
    }

    /// `text` goes to the pane, with Enter for a `send`, once a question that it needs is answered.
    fn goes(&mut self, text: String, send: bool, back: View) {
        if self.stays_closed(&back) {
            return;
        }
        if self.asks_first(&text, send).is_some() {
            self.asks_now(Asked::Lines { text, send }, back);
        } else {
            self.act(if send { "send" } else { "paste" }, text, back);
        }
    }

    /// The words of the question on screen. None where the buttons say it all.
    pub fn question(&self) -> Option<String> {
        let View::Ask { what, .. } = &self.view else { return None };
        Some(match what {
            Asked::Goes(_) => match self.basket.len() {
                1 => "This is the whole text, with your file reference.".into(),
                n => format!("This is the whole text, with your {n} file references."),
            },
            Asked::Refused { .. } => return None,
            Asked::Lines { text, send } => {
                let (verb, to) = if *send { ("Send", "to") } else { ("Put", "in") };
                let runs = self.runs_lines().replacen(&self.cap.cmd, "It", 1);
                format!("{verb} {} lines {to} {}? {runs}.", lines_of(text), self.cap.cmd)
            }
            Asked::Anyway { verb: "send", risk, .. } => format!("{risk} Send it all the same?"),
            Asked::Anyway { risk, .. } => format!("{risk} Put it in all the same?"),
            Asked::Words => "Your words in the box are not in this text. Put it in their place?".into(),
            Asked::NoRefs => format!("Take all {} file references out? This can't be undone.", self.basket.len()),
        })
    }

    /// True once the panel's pane is gone: the send's view `back` stays and says why, as a send ends the
    /// panel, and an answer in it with it.
    fn stays_closed(&mut self, back: &View) -> bool {
        if self.closed {
            self.view = back.clone();
            self.say(Level::Warn, CLOSED);
        }
        self.closed
    }

    /// `back` is the view the action was taken from, kept for a resume.
    fn act(&mut self, verb: &'static str, text: String, back: View) {
        let back = unasked(back);
        if self.stays_closed(&back) {
            return;
        }
        self.sent_basket = self.basket_body.take().or_else(|| self.written_basket(&back, &text));
        self.view = back;
        self.action = Some(Action { verb, text });
        self.exit();
    }

    /// "Put my words in as they are" with refs in the basket (#365 child 5): the draft and its refs as the
    /// pane's agent reads them (owner's D4), always on a screen that shows
    /// that exact text, even for a program that brackets its paste.
    fn send_basket(&mut self) {
        let base = std::path::Path::new(&self.cap.path);
        let text = crate::basket::expand(&self.draft, &self.basket, base, self.claude);
        match (text, self.basket_text()) {
            (Ok(text), Ok(body)) => {
                self.basket_body = Some(body);
                self.asks_now(Asked::Goes(text), View::Compose);
            }
            (Err(e), _) | (_, Err(e)) => self.say(Level::Error, e),
        }
    }

    /// The list of refs: ↑↓ move, the buttons take one or all out, and Esc is back to Compose.
    fn basket_key(&mut self, k: KeyEvent, sel: usize) {
        match k.code {
            KeyCode::Esc => self.view = View::Compose,
            KeyCode::Up | KeyCode::Char('k') => {
                self.view = View::Basket {
                    sel: sel.saturating_sub(1),
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let last = self.basket.len().saturating_sub(1);
                self.view = View::Basket { sel: (sel + 1).min(last) };
            }
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right | KeyCode::Enter => {
                self.row_key(k.code, View::Basket { sel });
            }
            _ => {}
        }
    }

    /// Writes `keep` to the pane's basket, and then lists it, with `sel` or the last one picked.
    fn keep_refs(&mut self, keep: Vec<crate::refs::Ref>, sel: usize) {
        match crate::basket::write(&self.pane, &keep) {
            Ok(()) => {
                self.basket_raw = crate::basket::body(&keep).unwrap_or_default();
                self.basket = keep;
                let sel = sel.min(self.basket.len().saturating_sub(1));
                (self.view, self.lit) = (View::Basket { sel }, 0);
            }
            Err(e) => self.say(Level::Error, format!("the basket is unchanged: {e}")),
        }
    }

    fn pane_project(&self) -> Project<'_> {
        Project {
            dir: self.work_dir(),
            repo: self.cap.repo.common(),
        }
    }

    /// Reads the templates and the earlier prompts and lists them. A list that is there keeps its search
    /// and its picked row, unless `select` names another.
    fn open_saved(&mut self, select: Option<&Key>) {
        self.found = None;
        let (project, waits) = self.project_yet();
        let templates = match &self.templates {
            Some(d) => shelf::list(d, project.as_deref().ok()),
            None => Err("HOME and XDG_CONFIG_HOME name no folder".into()),
        };
        let kept = self.earlier();
        let unlisted = project.err().filter(|_| !waits);
        let unlisted = unlisted.map(|why| format!("only the ones for every project are here: {why}"));
        // each earlier prompt is read, so one that is not there was deleted or fell out
        let all_read = matches!(self.history, Some(Ok(_))) && kept.as_ref().is_ok_and(|all| all.iter().all(|k| k.entry.is_ok()));
        let mut l = List::new(templates, kept, self.pane_project(), unlisted, crate::data::sessions::now());
        l.waits = waits;
        if let Some(was) = &self.saved {
            l.like(was);
        }
        if let Some(key) = select {
            l.pick(key);
        }
        let dir = self.templates.as_deref();
        if let Some(f) = self.unfinished.take_if(|f| f.over(dir)) {
            self.let_out(vec![f.plain()]);
        }
        if let Some(f) = &self.unfinished {
            l.mark(|item| f.on(item));
        }
        (self.saved, self.view, self.entry) = (Some(l), View::Saved, None);
        if all_read && self.unfinished.as_ref().is_some_and(Unfinished::of_prompt) {
            self.drop_lost();
        }
    }

    /// The text of the unfinished changes was deleted or fell out: they go, unless another row has it. The
    /// person may have deleted it for what is in it, so none of it goes to a tmux buffer.
    fn drop_lost(&mut self) {
        let Some(l) = &self.saved else { return };
        if self.unfinished.take_if(|f| !l.any(|item| f.on(item))).is_some() {
            let why = "your unfinished changes went with their text, which is not in the list any more";
            self.say(Level::Info, why);
        }
    }

    /// A new read of the agents, for the list of those that need the person.
    fn hears(&mut self) {
        let (View::Waiting { .. }, Some(Ok(ps))) = (&self.view, self.agents.as_ref().and_then(Agents::told)) else {
            return;
        };
        let (ps, now, was) = (ps.clone(), crate::data::sessions::now(), self.act_lit());
        match &mut self.waiting {
            Some(l) => l.read(ps, &self.pane, now),
            None => self.waiting = Some(Waiting::of(ps, &self.pane, now)),
        }
        // an Enter for the button before is not for this one
        self.acts += usize::from(self.act_lit() != was);
    }

    /// The agent of the lit row, or its name when it is gone. None with no list, as while nobody can say who needs the person.
    pub fn waits_on(&self) -> Option<Result<&Pane, String>> {
        let View::Waiting { sel } = self.view else { return None };
        self.waits()?.agent(sel)
    }

    /// The list of the agents that need the person, unless the last read of them failed.
    pub(crate) fn waits(&self) -> Option<&Waiting> {
        let failed = self.agents.as_ref().and_then(Agents::told).is_some_and(Result::is_err);
        self.waiting.as_ref().filter(|_| !failed)
    }

    fn waiting_key(&mut self, code: KeyCode, sel: usize) {
        self.note = None;
        let last = self.waits().map_or(0, Waiting::len).saturating_sub(1);
        let sel = match code {
            KeyCode::Esc => return self.view = View::Compose,
            KeyCode::Up | KeyCode::Char('k') => sel.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => sel + 1,
            KeyCode::PageUp => sel.saturating_sub(self.room),
            KeyCode::PageDown => sel + self.room,
            KeyCode::Home => 0,
            KeyCode::End => last,
            _ => return self.row_key(code, View::Waiting { sel }),
        };
        self.view = View::Waiting { sel: sel.min(last) };
    }

    /// Has cockpit-panel go to the agent that was picked, if its conversation still runs in its pane. Else the panel stays
    /// and says why.
    pub fn goes_there(&mut self, to: Option<&Path>, now: u64) {
        let Some(p) = self.opens.take() else { return };
        let why = match crate::data::agent_doing(&p.id) {
            Err(why) => format!("Not opened: {why}."),
            Ok(None) => gone(&p.called()),
            Ok(Some(new)) if !same_talk(&p, &new) => "Another conversation runs there now. Nothing was opened.".into(),
            Ok(Some(_)) => match to.map(|f| super::action::write_open(f, &p.id)) {
                Some(Ok(())) => return,
                Some(Err(e)) => format!("Not opened: {e}."),
                None => "Not opened: COCKPIT_ACTION is unset.".into(),
            },
        };
        self.stays(now);
        self.say(Level::Error, why);
    }

    fn saved_key(&mut self, k: KeyEvent, ctrl: bool) {
        let Some(l) = &mut self.saved else {
            return self.view = View::Compose;
        };
        self.note = None;
        match k.code {
            KeyCode::Esc => (self.saved, self.view) = (None, View::Compose),
            KeyCode::Enter | KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right => self.row_key(k.code, View::Saved),
            c if l.moved(c, self.room) => self.lit = 0,
            _ => {
                self.lit = 0;
                let left_out = l.typed(|text, cur| edit(text, cur, k, ctrl, false));
                self.cap_note(left_out);
            }
        }
    }

    /// The path of the project this pane is in, or why it is not known. It never guesses, as a
    /// template is saved under it (#3030).
    fn project(&self) -> Result<String, String> {
        let dir = self.pane_folder()?;
        // git's end is read first: the repo is there before it
        let ended = self.git_ended();
        let repo = self.cap.repo.common();
        if repo.is_none() {
            if !ended {
                return Err("git has not said yet which project this pane is in, try again in a moment".into());
            }
            // a git that failed or was too slow gives no repo either
            if git_entry_above(dir) {
                return Err("git did not say which repo this pane's folder is in, or the folder cannot be read".into());
            }
        }
        Ok(Project { dir, repo }.path().into())
    }

    fn git_ended(&self) -> bool {
        self.cap.repo.try_get().is_some()
    }

    /// [`App::project`], and whether git may still tell it.
    fn project_yet(&self) -> (Result<String, String>, bool) {
        let ended = self.git_ended();
        let project = self.project();
        let waits = project.is_err() && !ended;
        (project, waits)
    }

    /// The template `id`, whose file holds `file`, to fill in for this pane.
    fn fill_in(&mut self, id: &Id, file: Result<String, String>) {
        match file.and_then(|file| Fill::new(id, file, &self.here())) {
            Ok(f) => self.show_fill(f),
            Err(why) => self.say(Level::Error, format!("cannot be read: {why}")),
        }
    }

    fn show_fill(&mut self, f: Fill) {
        self.end_run();
        self.last_step = None;
        self.view = match f.fixed() {
            Some(_) => View::Result {
                label: f.id().name.clone(),
                text: f.text(),
                scroll: 0,
            },
            None => View::Fill,
        };
        let stale = f.stale(self.templates.as_deref());
        self.fill = Some(f);
        if let Some(why) = stale {
            self.say(Level::Warn, why);
        }
    }

    /// Esc left `f`, which stays as the one unfinished form. The words of an older one leave the panel.
    fn put_aside(&mut self, f: Unfinished) {
        if let Some(old) = self.unfinished.replace(f) {
            self.let_out(vec![old.plain()]);
        }
    }

    /// The saved template on screen when it has no places, also under the changes to it.
    pub fn fixed(&self) -> Option<&Form> {
        self.fill.as_ref()?.fixed()
    }

    /// The saved template whose places are on the changes screen.
    pub fn edits(&self) -> Option<&Id> {
        self.reuse.as_ref()?.from.as_ref().map(|(id, _)| id)
    }

    /// What this window has for the places that fill themselves.
    pub fn here(&self) -> Here {
        Here {
            folder: self.pane_folder().unwrap_or_default().into(),
            project: self.project().map(|p| project::name(&p)).unwrap_or_default(),
            branch: self.cap.repo.branch().unwrap_or_default().into(),
        }
    }

    /// The filled text is about to be used. False when an empty answer is to be seen first. The history
    /// gets it once for the same answers.
    fn uses_fill(&mut self, by: Do) -> bool {
        let name = (by != Do::Put).then(|| self.button(by, &View::Fill).name);
        let Some(f) = &mut self.fill else { return false };
        if let Some(empty) = f.gap(name) {
            self.say(Level::Warn, empty);
            return false;
        }
        let (label, text) = (format!("from the template {}", f.id().name), f.text());
        if self.history.is_some() && f.kept.as_ref() != Some(&text) {
            f.kept = Some(text.clone());
            let (repo, window) = (self.cap.repo.common(), &self.cap.name);
            self.written = Some(history::filled(f, &Wrote::Text(&label, &text), &self.cap.work.dir, repo, window));
        }
        true
    }

    fn leave_fill(&mut self) {
        let f = self.fill.take();
        let id = f.as_ref().map(|f| Key::Template(f.id().clone()));
        if let Some(mut f) = f.filter(|f| f.boxes.touched()) {
            f.of.get_or_insert_with(|| self.of());
            self.put_aside(Unfinished::Answers(f));
        }
        self.open_saved(id.as_ref());
    }

    /// Back to where Delete was pressed, on its first button.
    fn keep_saved(&mut self) {
        if let View::Delete { back, .. } = &self.view {
            (self.view, self.lit) = ((**back).clone(), 0);
        }
    }

    /// Deletes what was asked about, a template only while its file holds what it did, and reads the list
    /// again.
    fn delete_saved(&mut self, d: &Doomed) {
        let done = match (&d.key, &self.templates, &self.history) {
            (Key::Template(id), Some(dir), _) => shelf::delete(dir, id, &d.seen),
            (Key::Entry(name), _, Some(Ok(dir))) => history::delete(dir, name),
            _ => return,
        };
        let text = match &d.key {
            Key::Template(id) => Form::read(id, &d.seen).map(|f| f.marked()),
            Key::Entry(_) => Ok(d.text.clone()),
        };
        let its = text.is_ok_and(|text| self.goes_on(&text));
        (self.fill, self.note) = (None, None);
        self.open_saved(None);
        if its && done.is_ok() {
            self.drop_lost();
        }
        let lost = self.note.take();
        match done {
            Ok(()) => self.say(Level::Info, "deleted"),
            Err(why) => self.say(Level::Error, format!("not deleted: {why}")),
        }
        if let Some(n) = lost {
            self.say_too(n.level, n.text);
        }
    }

    /// "Reuse it" and "Add a place" on `text` open the changes that Esc left, and call nobody.
    fn goes_on(&self, text: &str) -> bool {
        self.unfinished.as_ref().is_some_and(|f| f.of_text(text))
    }

    /// The changes to the text on screen that Esc left ([`App::goes_on`]).
    fn go_on_with(&mut self) {
        if let Some(Unfinished::Changes(mut r)) = self.unfinished.take() {
            r.back = std::mem::replace(&mut self.view, View::Reuse { sel: 0, scroll: Some(0) });
            self.reuse = Some(r);
        }
    }

    /// "Reuse it" on `text`, which is on screen.
    fn new_reuse(&self, text: &str) -> Reuse {
        let mut r = Reuse::new(text, self.written_in(), self.view.clone(), self.kept || self.run.is_none());
        r.prompt = match self.run {
            Some(_) => self.kept,
            None => self.entry.is_some(),
        };
        match self.fixed() {
            Some(f) => r.of(f),
            None => r,
        }
    }

    /// The call that is out is "Reuse it", which has no run.
    pub fn asks_reuse(&self) -> bool {
        self.view == View::Busy && self.reuse.as_ref().is_some_and(|r| r.asking)
    }

    /// What the call of "Reuse it" sends, for a text that was written in `here`.
    fn reuse_sends(&self, here: &Here, secrets: usize) -> String {
        let own: Vec<_> = here.all().iter().filter(|(_, v)| !v.is_empty()).map(|(k, _)| *k).collect();
        let what = match own.as_slice() {
            [] => "this text".to_string(),
            [one] => format!("this text and its {one}"),
            [all @ .., last] => format!("this text, its {} and {last}", all.join(", ")),
        };
        let hidden = saved::count(secrets, "secret");
        format!("Sends {what} to {}, {hidden} hidden.", self.reuse_model())
    }

    pub fn reuse_model(&self) -> String {
        for_reuse(self.chosen()).model
    }

    /// Where the text on screen was written: an earlier prompt says it, any other is this window's.
    /// A saved template does not say it, so only what its text holds of this window's counts.
    fn written_in(&self) -> Here {
        if self.fixed().is_some() {
            let (text, here) = (self.fill.as_ref().map(Fill::text).unwrap_or_default(), self.here());
            let held = |v: String| if text.contains(&v) { v } else { String::new() };
            return Here {
                folder: held(here.folder),
                project: held(here.project),
                branch: held(here.branch),
            };
        }
        let Some((dir, repo, _)) = self.entry.as_ref().filter(|_| self.run.is_none()) else {
            return self.here();
        };
        let repo = repo.as_deref();
        Here {
            project: project::name(Project { dir, repo }.path()),
            folder: dir.clone(),
            branch: String::new(),
        }
    }

    fn ask_reuse(&mut self) {
        let Some(r) = &mut self.reuse else { return };
        if r.text.len() > reuse::SENT_MAX {
            let kb = reuse::SENT_MAX / 1024;
            self.reuse_over();
            return self.say(Level::Warn, format!("not sent: the text is over {kb} KB"));
        }
        r.asking = true;
        self.busy_back = Some(std::mem::replace(&mut self.view, View::Busy));
        (self.pending, self.building, self.list_wait, self.note) = (true, None, false, None);
        self.lit = self.first_lit();
    }

    /// The call is over. One that left no changes leaves nothing of it.
    fn reuse_over(&mut self) {
        if let Some(r) = &mut self.reuse {
            r.asking = false;
            self.reuse = self.reuse.take().filter(|r| r.done.is_some());
        }
    }

    /// The reply: its changes on a screen, or a line on the text it came from that says why not.
    fn reuse_reply(&mut self, a: Result<String, Fail>) {
        let why = match a {
            Ok(out) => {
                // the new changes are in place of the ones these words were typed in
                let typed = self.reuse.as_ref().map(|r| r.typed(|e| !e.mine)).unwrap_or_default();
                match self.reuse.as_mut().map(|r| r.take(out)) {
                    Some(Err(why)) => Some(format!("{why}. The lit button tries again.")),
                    _ => {
                        self.let_out(typed);
                        None
                    }
                }
            }
            Err(f) => {
                let line = self.failed(&f);
                // its own limit is not @cockpit_panel_timeout, which a timeout's advice names
                let advice = hint(&f).filter(|_| !matches!(f, Fail::Timeout));
                Some(advice.map_or(line.clone(), |h| format!("{line}; {h}")))
            }
        };
        let back = self.busy_back.take().unwrap_or(View::Compose);
        self.view = if why.is_some() {
            back
        } else {
            View::Reuse { sel: 0, scroll: Some(0) }
        };
        self.reuse_over();
        self.lit = self.first_lit();
        if let Some(why) = why {
            // the next Enter tries again, and does not put the text in the pane
            let retry = |b: &Button<Do>| matches!(b.act, Do::Reuse | Do::Again);
            self.lit = self.buttons(&self.view).iter().position(retry).unwrap_or(0);
            self.say(Level::Error, why);
        }
    }

    fn reuse_key(&mut self, k: KeyEvent, sel: usize, scroll: Option<usize>) {
        self.note = None;
        let here = self.view.clone();
        let Some(plan) = self.reuse.as_mut().and_then(|r| r.done.as_mut()).map(|(_, p)| p) else {
            return self.leave_reuse();
        };
        // what was left out is picked too, so that it scrolls into view
        let (n, all) = (plan.edits.len(), plan.edits.len() + plan.left.len());
        let pick = |sel: usize| (usize::from(sel < n), View::Reuse { sel, scroll: None });
        match k.code {
            KeyCode::Esc => self.leave_unsaved(),
            KeyCode::Char(' ') => {
                if let Err(why) = plan.flip(sel) {
                    self.say(Level::Info, why);
                }
            }
            KeyCode::Up | KeyCode::Char('k') if all > 0 => (self.lit, self.view) = pick(sel.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') if all > 0 => (self.lit, self.view) = pick((sel + 1).min(all - 1)),
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right | KeyCode::Enter => self.row_key(k.code, here),
            c => {
                if let Some(top) = self.scrolled(c, scroll.unwrap_or(self.bottom)) {
                    self.view = View::Reuse { sel, scroll: Some(top) };
                }
            }
        }
    }

    /// The change `sel` has words that nobody kept.
    fn left_in(&self, sel: usize) -> bool {
        let plan = self.reuse.as_ref().and_then(Reuse::plan);
        plan.and_then(|p| p.edits.get(sel)).is_some_and(|e| e.typed.is_some())
    }

    /// `^Z` on the change `sel`: the words that "Take back" or Esc left in it.
    fn reopen_change(&mut self, sel: usize) {
        self.note = None;
        if self.left_in(sel) {
            self.act_on(Do::Correct, self.view.clone());
        } else {
            self.say(Level::Info, "nothing typed was left in this change");
        }
    }

    /// Back to the text it came from. Changes that are saved nowhere stay as the unfinished form.
    fn leave_unsaved(&mut self) {
        let left = self.reuse.clone().filter(Reuse::unsaved);
        if let Some(r) = left {
            self.put_aside(Unfinished::Changes(r));
        }
        self.leave_reuse();
    }

    /// Back to the text it came from.
    fn leave_reuse(&mut self) {
        let r = self.reuse.take();
        // a panel that came back has not read the list yet
        if let Some((id, _)) = r.as_ref().and_then(|r| r.from.as_ref()) {
            let key = Key::Template(id.clone());
            return self.open_saved(Some(&key));
        }
        self.view = r.map_or(View::Compose, |r| r.back);
    }

    /// The boxes on screen: of the change that is open, of the name, or of a template's answers.
    pub fn boxes(&self) -> Option<&Boxes> {
        match self.view {
            View::Fill => self.fill.as_ref().map(|f| &f.boxes),
            View::Change => self.reuse.as_ref()?.one.as_ref().map(|o| &o.boxes),
            View::Name => self.reuse.as_ref().map(|r| &r.name),
            _ => None,
        }
    }

    fn boxes_mut(&mut self) -> Option<&mut Boxes> {
        match self.view {
            View::Fill => self.fill.as_mut().map(|f| &mut f.boxes),
            View::Change => self.reuse.as_mut()?.one.as_mut().map(|o| &mut o.boxes),
            View::Name => self.reuse.as_mut().map(|r| &mut r.name),
            _ => None,
        }
    }

    /// The cursor is on whom the template is for, which is switched and not typed.
    pub fn on_whom(&self) -> bool {
        self.boxes().and_then(Boxes::on).is_some_and(|i| self.is_whom(i))
    }

    /// Whether the box `i` of the screen is a switch, which takes no text.
    pub fn is_whom(&self, i: usize) -> bool {
        self.view == View::Name && i == 2
    }

    fn box_key(&mut self, k: KeyEvent, ctrl: bool) {
        self.note = None;
        let (n, whom) = (self.buttons(&self.view).len(), self.on_whom());
        let fills = self.view == View::Fill;
        let Some(b) = self.boxes_mut() else {
            return self.leave_reuse();
        };
        match k.code {
            KeyCode::Esc if fills => self.leave_fill(),
            KeyCode::Esc => self.back_to_changes(),
            KeyCode::Enter => self.row_key(k.code, self.view.clone()),
            KeyCode::PageUp | KeyCode::PageDown => self.slide(k.code),
            KeyCode::Left | KeyCode::Right | KeyCode::Char(' ') if whom => self.switch_whom(),
            c if b.moved(c, n) => self.lit = b.lit(),
            _ if whom => {}
            _ => {
                let left_out = b.key(k, ctrl);
                self.cap_note(left_out);
            }
        }
    }

    /// The words that can become a place.
    fn picks(&self) -> Option<Picks> {
        self.reuse.as_ref().and_then(Reuse::plan).map(|p| Picks::new(p, [""; 2]))
    }

    /// On to picking words, on the one where the text's `start` is.
    fn pick_words(&mut self, start: usize) {
        let Some(p) = self.picks() else { return };
        if p.words.is_empty() {
            return self.say(Level::Info, "every word is in a place already");
        }
        let at = p.find(start);
        (self.view, self.lit) = (
            View::Words {
                from: at,
                to: at,
                tapped: false,
            },
            0,
        );
    }

    fn words_key(&mut self, k: KeyEvent, from: usize, to: usize) {
        self.note = None;
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        let Some(p) = self.picks() else { return self.leave_reuse() };
        let (cells, last) = (self.cells.borrow().clone(), p.words.len().saturating_sub(1));
        let far = |down| {
            (0..self.room.max(2) - 1)
                .try_fold(to, |i, _| words::beside(&cells, i, down).ok_or(i))
                .unwrap_or_else(|i| i)
        };
        let next = match k.code {
            KeyCode::Left => to.saturating_sub(1),
            KeyCode::Right => (to + 1).min(last),
            KeyCode::Up => words::beside(&cells, to, false).unwrap_or(to),
            KeyCode::Down => words::beside(&cells, to, true).unwrap_or(to),
            KeyCode::PageUp => far(false),
            KeyCode::PageDown => far(true),
            KeyCode::Home => 0,
            KeyCode::End => last,
            KeyCode::Enter => return self.row_key(k.code, self.view.clone()),
            KeyCode::Esc => {
                return match self.reuse.as_ref().is_some_and(|r| r.from.is_some() || r.asked() || r.unsaved()) {
                    true => self.view = View::Reuse { sel: 0, scroll: Some(0) },
                    false => self.leave_reuse(),
                };
            }
            _ => return,
        };
        if !shift {
            self.view = View::Words {
                from: next,
                to: next,
                tapped: false,
            };
        } else if p.joined(from, next) {
            self.view = View::Words {
                from,
                to: next,
                tapped: false,
            };
        } else {
            self.say(Level::Info, "a place or a change of yours is there, so the words stop at it");
        }
    }

    /// The picked words become a place, which opens for its name.
    fn picked_words(&mut self) {
        let View::Words { from, to, .. } = self.view else { return };
        let Some(at) = self.picks().and_then(|p| p.at(from, to)) else {
            return;
        };
        match self.reuse.as_mut().map(|r| r.pick(&at)) {
            Some(Ok(())) => (self.view, self.lit) = (View::Change, 0),
            Some(Err(why)) => self.say(Level::Warn, why),
            None => {}
        }
    }

    /// Closes the open change as its boxes have it, or taken back.
    fn close_change(&mut self, keep: bool) {
        let Some(r) = &mut self.reuse else { return };
        let sel = r.one.as_ref().map_or(0, |o| o.at);
        let words = r.edit().map_or(0, |e| e.start());
        let gone = !keep && r.one.as_ref().is_some_and(|o| o.fresh && !o.boxes.touched());
        match r.close(keep) {
            Ok(()) if gone => self.pick_words(words),
            Ok(()) => self.view = View::Reuse { sel, scroll: None },
            Err(why) => self.say(Level::Warn, why),
        }
    }

    /// Back to the changes, on the one that was open.
    fn back_to_changes(&mut self) {
        let Some(r) = &mut self.reuse else { return };
        let Some(one) = &r.one else {
            self.view = View::Reuse { sel: 0, scroll: Some(0) };
            return;
        };
        let sel = one.at;
        // words that were just picked go back too, to be picked anew
        if one.fresh && !one.boxes.touched() {
            return self.close_change(false);
        }
        match r.leave() {
            Ok(()) => self.view = View::Reuse { sel, scroll: None },
            Err(why) => self.say(Level::Warn, why),
        }
    }

    /// The new template is for every project, or only for this pane's.
    fn switch_whom(&mut self) {
        let project = self.project();
        let Some(r) = &mut self.reuse else { return };
        let to = match (&r.owner, project) {
            (Owner::Only(_), _) => Owner::Every,
            (Owner::Every, Ok(path)) => Owner::Only(path),
            (Owner::Every, Err(why)) => return self.say(Level::Warn, format!("still for every project: {why}")),
        };
        r.name.all[2].text = to.whom();
        r.owner = to;
    }

    /// Whether the new template opens to fill in once it is saved: it has a place, and the history keeps
    /// the text it came from, which is on no screen then.
    fn fills_next(&self) -> bool {
        let form = self.reuse.as_ref().and_then(Reuse::form);
        form.is_some_and(|f| !f.rows().is_empty()) && self.reuse.as_ref().is_some_and(|r| r.kept)
    }

    /// Saves the template under the name in the box, or asks first. `yes` is the question just answered.
    fn save_named(&mut self, yes: Option<&About>) {
        let Some(r) = &self.reuse else { return };
        let (Some(f), named) = (r.form(), r.named()) else { return };
        if let Err(why) = named {
            if let Some(b) = self.boxes_mut() {
                b.pick(0);
            }
            self.lit = 0;
            return self.say(Level::Warn, why);
        }
        self.save_new(f, yes);
    }

    /// Saves the new template `f` when its name is free. Else [`View::Taken`] asks which one stays.
    fn save_new(&mut self, f: Form, yes: Option<&About>) {
        match f.save(self.templates.as_deref(), yes) {
            Act::Saved(said) => {
                let (id, fills) = (f.id(), self.fills_next());
                self.left_saved(&id, said);
                if fills && let Some(dir) = &self.templates {
                    let file = read_small(&id.file(dir), super::template::FILE_MAX);
                    self.fill_in(&id, file);
                }
            }
            Act::There(there) => {
                let Some(dir) = &self.templates else { return };
                let id = f.id();
                // by the name that was typed: `ship-3` after `ship-2`, not `ship-2-2`
                let free = self
                    .reuse
                    .as_ref()
                    .and_then(Reuse::form)
                    .map_or(id.clone(), |typed| typed.id())
                    .free(dir);
                let again = match &self.view {
                    View::Taken { id: was, .. } if *was == id => Some(format!("{} was changed meanwhile", id.name)),
                    View::Taken { .. } => Some(format!("{} was just taken", id.name)),
                    _ => None,
                };
                (self.view, self.lit) = (View::Taken { id, there, free }, 0);
                self.asks += 1;
                if let Some(why) = again {
                    self.say(Level::Warn, format!("nothing is saved: {why}, so this asks again"));
                }
            }
            Act::Ask(about, words) => self.ask_first(about, words),
            Act::Failed(why) => self.say(Level::Error, why),
        }
    }

    /// The changes are in the template `id`: back to the text, or to the list when that was a template too.
    fn left_saved(&mut self, id: &Id, said: String) {
        let edited = self.reuse.as_ref().is_some_and(|r| r.from.is_some());
        let typed = self.reuse.as_ref().map(|r| r.typed(|_| true)).unwrap_or_default();
        self.let_out(typed);
        self.leave_reuse();
        if edited || self.fixed().is_some() {
            self.fill = None;
            self.open_saved(Some(&Key::Template(id.clone())));
        }
        self.say(Level::Info, said);
    }

    fn entry_key(&mut self, k: KeyEvent, scroll: usize) {
        match k.code {
            KeyCode::Esc => self.view = View::Saved,
            KeyCode::Enter | KeyCode::Tab | KeyCode::BackTab => self.row_key(k.code, View::Entry { scroll }),
            c => {
                self.view = View::Entry {
                    scroll: self.scrolled(c, scroll).unwrap_or(scroll),
                }
            }
        }
    }

    /// Opens the picked saved prompt: a template to fill in, an earlier prompt in the view it was first
    /// shown in. A run left by a cancelled call goes: Write it again would ask it, and an insert would
    /// count its refs as sent. Its request is still Compose's draft.
    fn use_saved(&mut self) {
        let e = match self.saved.as_ref().and_then(List::selected) {
            Some(Item::Template(s)) => {
                let (id, file) = (s.id.clone(), s.seen.clone());
                return match self.unfinished.take_if(|f| f.answers(&id)) {
                    Some(Unfinished::Answers(f)) => self.show_fill(f),
                    _ => self.fill_in(&id, file),
                };
            }
            Some(Item::Entry(k)) => k.entry.clone().ok(),
            None => None,
        };
        let Some(e) = e else { return };
        let from = self.saved.as_ref().and_then(List::project);
        self.open_entry(e, from);
    }

    /// Opens the earlier prompt `e`, `from` the project of that name.
    fn open_entry(&mut self, e: history::Entry, from: Option<String>) {
        self.end_run();
        self.last_step = None;
        let (dir, repo) = (e.dir.as_str(), e.repo.as_deref());
        let other = !Project { dir, repo }.same(self.pane_project());
        let from = from.filter(|_| other);
        self.entry = Some((e.dir, e.repo, from));
        self.by_search = false;
        self.view = if e.steps.is_empty() {
            View::Result {
                label: e.label,
                text: e.text,
                scroll: 0,
            }
        } else {
            View::Steps {
                label: e.label,
                done: vec![false; e.steps.len()],
                items: e.steps,
                sel: 0,
            }
        };
    }

    /// The places of the picked template, to change them.
    fn rework(&mut self) {
        let Some(Item::Template(s)) = self.saved.as_ref().and_then(List::selected) else {
            return;
        };
        let (id, read) = (s.id.clone(), s.seen.clone());
        let made = match self.unfinished.take_if(|f| f.changes(&id)) {
            Some(Unfinished::Changes(r)) => Ok(r),
            _ => read.and_then(|file| Reuse::edit_saved(&id, file, self.here())),
        };
        match (made, &self.templates) {
            (Ok(r), _) => {
                self.reuse = Some(r);
                (self.view, self.lit) = (View::Reuse { sel: 0, scroll: None }, 0);
            }
            (Err(why), Some(dir)) => {
                let file = crate::store::shown(&id.file(dir));
                self.say(Level::Warn, format!("can't be changed here: {why}. You can edit its file, {file}"));
            }
            (Err(why), None) => self.say(Level::Warn, why),
        }
    }

    /// The conversation has an answer in it, a paid call that is nowhere else (#2979).
    pub fn explain_answered(&self) -> bool {
        self.run.as_ref().is_some_and(Run::answered)
    }

    /// "Edit it here" on an answer (#365 child 5, flow A;
    /// #1571): Compose with the answer's `<prompt>`, or the owner's D8 template,
    /// cut to [`PREFILL_MAX`]. An ask's template opens `About <lines>:` and its
    /// lines go in the basket, so the send carries them as a ref. An Explain has
    /// no lines to send. Esc there is back at the answer, the thread kept (D3).
    fn prefill(&mut self, scroll: usize) {
        let Some((text, ask_ref)) = self.answers_draft() else { return };
        let same = self.is_in_box(&text);
        (self.draft, self.cur) = (String::new(), 0);
        let n = put(&mut self.draft, &mut self.cur, &text);
        if !same {
            self.filled = self.draft.clone();
        }
        self.cap_note(n);
        if let Some(rf) = ask_ref
            && !self.basket.contains(&rf)
        {
            // Ref::new followed symlinks just now, so the path can differ from the one the ask
            // checked: a symlink made or retargeted since the load, or one a restored state names
            // (#1886)
            if let Err(e) = rf.text_ok() {
                self.say(Level::Warn, format!("{e}; the ask's ref is not in the basket"));
            } else {
                self.basket.push(rf.clone());
                if let Err(e) = crate::basket::add(&self.pane, rf) {
                    let why = format!("the ref goes with these words only, not in the pane's basket: {e}");
                    self.say(Level::Error, why);
                }
            }
        }
        self.out = OutType::Prompt;
        self.compose_back = Some(View::Answer { scroll });
        self.view = View::Compose;
    }

    /// The draft that an answer gives, and the ref of the lines it was asked about.
    fn answers_draft(&self) -> Option<(String, Option<crate::refs::Ref>)> {
        let r = self.run.as_ref()?;
        let (about, ask_ref) = match &r.flow {
            Flow::Ask(a) => (
                format!("About {}: ", a.at),
                crate::refs::Ref::new(a.repo.join(&a.path), Some(a.asked), None).ok(),
            ),
            _ => (String::new(), None),
        };
        let text = match &r.ready {
            Some(p) => p.clone(),
            None => {
                let q = r.log.iter().find(|(you, _)| *you).map_or("", |l| l.1.trim());
                let last = r.log.iter().rfind(|(you, _)| !you).map_or("", |l| l.1.as_str());
                let first = last.trim().split("\n\n").next().unwrap_or("").trim();
                format!("{about}{q}\n{first}")
            }
        };
        // the model's text goes in the draft without OSC sequences (#575), and pasted()'s
        // sanitize drops every character pick::breaks_line names but a tab and a newline
        let clean = pasted(&super::action::strip_escapes(&text), true);
        Some((cut_prefill(clean.trim_end()), ask_ref))
    }

    /// The lit row and the rows of the list, while it is open and the typed line has any. None while it is one of
    /// earlier prompts.
    pub fn commands(&self) -> Option<(usize, Vec<Row>)> {
        let all = self.list.filter(|_| self.found.is_none()).map(|_| self.named());
        let all = all.filter(|all| !all.is_empty())?;
        Some((self.list?.min(all.len() - 1), all))
    }

    /// Whether the line in the box has a list under it.
    pub fn lists(&self) -> bool {
        self.commands().is_some() || self.list.is_some() && self.found.is_some()
    }

    /// Whether the line in the box is for cockpit: its list has more than the row that puts it in the pane.
    pub fn asks_cockpit(&self) -> bool {
        self.lists() && !self.commands().is_some_and(|(_, all)| matches!(all[..], [Row::AsIs]))
    }

    fn there(&self) -> commands::There {
        commands::There {
            agent: self.cap.agent.is_some(),
            claude: self.on_claude(),
        }
    }

    /// The rows for the line in the box.
    fn named(&self) -> Vec<Row> {
        if self.view == View::Compose {
            commands::rows(&self.draft, self.there())
        } else {
            vec![]
        }
    }

    fn earlier(&self) -> Result<Vec<history::Kept>, String> {
        match &self.history {
            Some(Ok(d)) => history::list(d),
            Some(Err(why)) => Err(why.clone()),
            None => Ok(vec![]),
        }
    }

    /// The earlier prompts under the box are those with the words of its line, while its list is open.
    fn look_in_earlier(&mut self) {
        if self.view != View::Compose {
            return;
        }
        let Some(words) = self.list.and_then(|_| commands::search(&self.draft)) else {
            return self.found = None;
        };
        let waits = !self.git_ended();
        if self.found.as_ref().is_none_or(|l| l.waits && !waits) {
            let mut l = List::earlier(self.earlier(), self.pane_project(), crate::data::sessions::now());
            l.waits = waits;
            if let Some(was) = &self.found {
                l.like(was);
            }
            self.found = Some(l);
        }
        if let Some(l) = &mut self.found {
            l.search(words);
        }
    }

    /// Opens the newest prompt of this project, or says why there is none.
    fn open_last(&mut self) {
        let kept = match self.earlier() {
            Ok(kept) => kept,
            Err(why) => return self.say(Level::Error, format!("The earlier prompts cannot be read: {why}")),
        };
        let mut l = List::earlier(Ok(kept), self.pane_project(), crate::data::sessions::now());
        match l.last(self.pane_project()) {
            Err(why) => self.say(Level::Error, why),
            Ok(Some(key)) => {
                l.pick(&key);
                self.found = Some(l);
                self.open_found();
            }
            Ok(None) => {
                let (project, waits) = self.project_yet();
                let why = project.err().filter(|_| waits);
                self.say(Level::Info, why.unwrap_or("No prompt was written here yet.".into()));
            }
        }
    }

    /// A command of the list opens something in the box's place.
    fn leave_box(&mut self) {
        // words that the command doesn't take stay for the prompt they may be, and a search for the way back
        if !commands::words(&self.draft) && commands::search(&self.draft).is_none() {
            (self.draft, self.cur) = Default::default();
        }
        self.list = None;
        // nothing leads back from the command to the answer under the box, so that is the last answer now
        if self.compose_back.take().is_some() {
            self.end_run();
        }
    }

    /// Opens the picked one of the earlier prompts that were found.
    fn open_found(&mut self) {
        let picked = self.found.as_ref().and_then(|l| Some((l.entry()?.clone(), l.project())));
        if let Some((e, from)) = picked {
            self.leave_box();
            self.open_entry(e, from);
            self.by_search = commands::search(&self.draft).is_some();
        }
    }

    /// From an earlier prompt that the box opened back to the box, and to the list that its line has.
    fn leave_found(&mut self) {
        (self.entry, self.view) = (None, View::Compose);
        self.list = commands::search(&self.draft).map(|_| 0);
    }

    fn open_list(&mut self) {
        self.last.close();
        (self.list, self.lit) = (Some(0), 0);
    }

    /// The box's words as the next panel gets them: a line that only looks for a command is none.
    pub fn kept_draft(&self) -> &str {
        if commands::looks(&self.draft, self.there()) {
            ""
        } else {
            &self.draft
        }
    }

    fn compose_key(&mut self, k: KeyEvent, ctrl: bool) {
        self.note = None;
        if self.lists() {
            let (sel, n) = self.commands().map_or((0, 1), |(sel, all)| (sel, all.len()));
            match k.code {
                KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown if self.found.is_some() => {
                    self.lit = 0;
                    let page = self.room;
                    self.found.as_mut().map(|l| l.moved(k.code, page));
                    return;
                }
                KeyCode::Up | KeyCode::Down => {
                    let to = if k.code == KeyCode::Up {
                        sel.saturating_sub(1)
                    } else {
                        (sel + 1).min(n - 1)
                    };
                    return (self.list, self.lit) = (Some(to), 0);
                }
                KeyCode::Esc if commands::words(&self.draft) => return self.list = None,
                KeyCode::Esc => return self.clear_box(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL)),
                _ => {}
            }
        }
        match k.code {
            KeyCode::Esc => match self.compose_back.take() {
                Some(v) => self.view = v,
                None => self.exit(),
            },
            // an Enter with Alt or Shift is a new line, as Ctrl+J is
            KeyCode::Enter if k.modifiers.is_empty() => self.row_key(k.code, View::Compose),
            KeyCode::Tab | KeyCode::BackTab => self.row_key(k.code, View::Compose),
            KeyCode::Left | KeyCode::Right if self.lit > 0 => self.row_key(k.code, View::Compose),
            // from More on they move the light, and not past the last button
            KeyCode::Up | KeyCode::Down if self.lit > 0 => {
                let last = self.buttons(&View::Compose).len() - 1;
                self.lit = if k.code == KeyCode::Up {
                    self.lit - 1
                } else {
                    last.min(self.lit + 1)
                };
            }
            // by row as drawn, so the box's width as `render` wraps it; before a frame, unwrapped
            KeyCode::Up | KeyCode::Down => {
                let w = self.box_at().map_or(usize::MAX, |b| b.on.width.into());
                self.cur = super::view::vertical(&self.draft, self.cur, w, k.code == KeyCode::Up);
            }
            _ => {
                self.lit = 0;
                let (had, rows) = (!self.draft.is_empty(), self.named().len());
                let n = edit(&mut self.draft, &mut self.cur, k, ctrl, true);
                if self.named().len() != rows {
                    self.list = self.list.map(|_| 0);
                }
                // the kind goes with the text it was for
                if had && self.draft.is_empty() {
                    self.out = usual(&self.cap);
                }
                self.cap_note(n)
            }
        }
    }

    /// The kinds to pick from, this window's usual one first. "Let Claude pick" is there where it is that one.
    pub fn kinds(&self) -> Vec<Kind> {
        let (usual, mut all) = (usual(&self.cap), KINDS.to_vec());
        all.retain(|x| x.out != OutType::Auto || x.out == usual);
        for x in &mut all {
            if x.out == OutType::Command && self.on_claude() {
                x.note = "you run it yourself, Claude here does not run it";
            }
            if x.out == usual && usual != OutType::Auto {
                x.note = if self.on_claude() {
                    "the usual choice, as this pane runs Claude"
                } else {
                    "the usual choice, as this pane runs a shell"
                };
            }
        }
        all.sort_by_key(|x| x.out != usual);
        all
    }

    pub fn on_claude(&self) -> bool {
        usual(&self.cap) == OutType::Prompt
    }

    /// What putting the box's words in the pane does.
    fn as_is_line(&self) -> String {
        let place = if self.on_claude() { "Claude's box" } else { "the pane" };
        match self.asks_first(&self.draft, false) {
            None => format!("No model. They go into {place} and are not sent."),
            Some(why) => format!("No model. Asks first, as {why}."),
        }
    }

    /// A text on a Claude pane that is no prompt because its kind was picked from the list
    /// (#3108): the title says so, and the main button writes the same words as a prompt.
    pub fn picked(&self) -> bool {
        let out = self.run.as_ref().and_then(|r| match r.flow {
            Flow::Write { out, .. } => Some(out),
            _ => None,
        });
        self.on_claude() && out.is_some_and(|o| !matches!(o, OutType::Prompt | OutType::Auto))
    }

    /// What the run's next call sends and costs, once `step` made it ready to go, as the button's own act
    /// does.
    fn costs(&self, step: impl FnOnce(&mut Run)) -> (String, String) {
        let Some(mut r) = self.run.clone() else { return Default::default() };
        step(&mut r);
        self.costs_of(&r)
    }

    /// What the call of `r` sends and costs, for the button that starts it: its line, and the whole
    /// sentence. It names the parts that the request is written from ([`parts`]).
    fn costs_of(&self, r: &Run) -> (String, String) {
        let flow = &r.flow;
        let (refs, changes) = (self.write_refs(flow), self.changes_part(flow));
        let holds = parts(flow, &self.cap, &r.turns, 0, &refs, changes.as_ref(), Repo::try_get);
        // the person's own words come first
        let (mut own, mut sent, mut hidden) = (vec![], vec![], 0);
        for part in &holds {
            match *part {
                Part::Request(_) | Part::Text(_) => own.push("your words".to_string()),
                Part::Talk(turns) => own.extend(said(flow, turns)),
                Part::Code(a) => {
                    hidden += a.hidden;
                    let at = crate::pick::clean(&a.at);
                    sent.push(format!("the lines you picked ({at}, {} hidden)", saved::count(a.hidden, "secret")));
                }
                Part::Screen(_) => {
                    hidden += self.screen_hidden;
                    let lines = saved::count(self.screen_lines(), "line");
                    let secrets = saved::count(self.screen_hidden, "secret");
                    sent.push(format!("this pane's name and screen ({lines}, {secrets} hidden)"));
                }
                Part::Window => sent.push("its folder".into()),
                Part::Repo => sent.push("the git state".into()),
                Part::Refs(refs) => {
                    let mut names: Vec<_> = refs.iter().take(3).map(|r| crate::pick::clean(&r.text)).collect();
                    if refs.len() > 3 {
                        names.push(format!("{} more", refs.len() - 3));
                    }
                    sent.push(format!("the file names in your basket ({})", names.join(", ")));
                }
                Part::Agent(_) => sent.push("its folder, what its agent does and was asked".into()),
                Part::Changes(_) => sent.push("the list of what changed".into()),
                // the panel's own words to Claude, with nothing in them that is not named above
                Part::OutType(_) | Part::Session(_) | Part::QuestionsLeft(_) => {}
            }
        }
        own.append(&mut sent);
        let last = own.pop().unwrap_or_default();
        let what = if own.is_empty() {
            last
        } else {
            format!("{} and {last}", own.join(", "))
        };
        let (may, reads) = match flow {
            Flow::Ask(_) => (Some("may read files and the web"), " It may read the project's files and the web."),
            _ if self.explores(flow) => (Some("may read files"), " It may read the project's files."),
            _ => (None, ""),
        };
        let mut more: Vec<String> = may.into_iter().map(Into::into).collect();
        if !refs.is_empty() {
            more.push(saved::count(refs.len(), "file name"));
        }
        more.extend(hides(hidden));
        let (cost, model) = (r.cost(), &r.model);
        let limit = self.profile_for(flow).budget_usd;
        let (each, stops) = limit.map_or_else(Default::default, |usd| {
            let each = if cost == COST { "" } else { "each " };
            (format!(", {each}stops at ${usd:.2}"), format!(" A call stops at ${usd:.2}."))
        });
        (
            short(model, &format!("{}{each}", cost.0), more),
            format!("Sends {what} to {model}.{reads}{stops} {}", cost.1),
        )
    }

    fn button(&self, act: Do, view: &View) -> Button<Do> {
        let steps = matches!(view, View::Steps { .. });
        let (mut whole, mut now) = (String::new(), String::new());
        let mut paid = |(line, says): (String, String)| {
            whole = says;
            line
        };
        let (name, line): (&'static str, String) = match act {
            Do::Write => {
                let run = self.write_run();
                (self.kind().verb, paid(self.costs_of(&run)))
            }
            Do::Fix => {
                let run = self.fix_run();
                ("Fix my spelling only", paid(self.costs_of(&run)))
            }
            Do::AsIs => {
                let line = match self.basket.len() {
                    0 => self.as_is_line(),
                    1 => "No model. Your file reference goes with them. Shows the text first.".into(),
                    n => format!("No model. Your {n} file references go with them. Shows the text first."),
                };
                (AS_IS, line)
            }
            Do::Explore => {
                now = if self.explore { "on" } else { "off" }.into();
                ("Read the project files first", "Better file names, and a call costs more.".into())
            }
            Do::Kind => {
                let name = self.kind().name;
                let (first, rest) = name.split_at(1);
                now = first.to_lowercase() + rest;
                ("What to write", "Opens the list. It holds for one text.".into())
            }
            Do::Model => {
                let r = self.write_route();
                let next = MODELS[(self.picked.unwrap_or(self.model) + 1) % MODELS.len()];
                now = match self.chosen() {
                    "auto" => format!("picked for you ({})", r.model),
                    m => m.to_string(),
                };
                let next = if next == "auto" { "the one picked for you" } else { next };
                let line = match &r.suggest {
                    Some((m, why)) => format!("{m} may do better: {why}. Enter takes {next}."),
                    None => format!("Enter takes {next}."),
                };
                ("Model", line)
            }
            Do::Refs => {
                now = self.basket.len().to_string();
                ("File references", "Opens the list, to see them or take one out.".into())
            }
            Do::Settings => ("Settings…", "Opens over this panel, which stays as it is.".into()),
            Do::Saved => ("Saved prompts", "Your templates and earlier prompts.".into()),
            Do::Question => (
                "Claude's question",
                "Opens it again, with no new call. Your words stay in the box.".into(),
            ),
            // a row of More has one line for it on a phone
            Do::Reopen if self.asked.is_some() => ("Last answer", "Opens it again, with no new call.".into()),
            Do::Reopen => (
                "Last answer",
                "Opens it again, with no new call. Your words stay in the box.".into(),
            ),
            Do::Use => match self.saved.as_ref().and_then(List::selected) {
                Some(Item::Template(s)) => {
                    let (n, title) = (s.form.as_ref().map_or(0, |f| f.rows().len()), s.id.title());
                    match n {
                        _ if self.unfinished.as_ref().is_some_and(|f| f.answers(&s.id)) => {
                            ("Fill it in", "Opens your answers again, which are not finished.".into())
                        }
                        0 => ("Open it", format!("Opens the text of {title}.")),
                        n => ("Fill it in", format!("Opens the {} of {title}.", saved::count(n, "question"))),
                    }
                }
                _ => ("Open it", OPENS.into()),
            },
            Do::Rework
                if matches!(
                    (&self.unfinished, self.saved.as_ref().and_then(List::selected)),
                    (Some(f), Some(Item::Template(s))) if f.changes(&s.id)
                ) =>
            {
                (
                    "Change",
                    "Opens your changes again, which are not finished. Nothing is sent.".into(),
                )
            }
            Do::Rework => ("Change", "Opens its places, their questions and its name. Nothing is sent.".into()),
            Do::Asked => (
                "What you asked",
                "Opens your words, each question with your answer, and the text.".into(),
            ),
            Do::Ask => ("Ask about this screen", "What happens here, and what is next.".into()),
            Do::Back => ("Back", "No paid call.".into()),
            Do::Open if matches!(view, View::Waiting { .. }) => match self.waits_on() {
                Some(Err(name)) => ("Open", gone(&name)),
                _ => ("Open", "No paid call.".into()),
            },
            Do::Open => match (self.commands(), &self.found) {
                (Some((sel, all)), _) => match all[sel] {
                    Row::Command(c) => ("Open", c.line.into()),
                    Row::AsIs => ("Put in pane", self.as_is_line()),
                },
                (_, Some(l)) => match l.selected() {
                    Some(Item::Entry(k)) if k.entry.is_ok() => ("Open", OPENS.into()),
                    Some(_) => ("Open", "It cannot be read.".into()),
                    None => ("Open", "No earlier prompt to open.".into()),
                },
                _ => ("Open", String::new()),
            },
            Do::Put => {
                let (place, then) = if self.on_claude() {
                    ("Claude's box", "You press Enter there to send it.")
                } else {
                    ("the pane", "Nothing runs until you press Enter there.")
                };
                let ends = if steps { "comes back here" } else { "closes this panel" };
                let line = match self.asks_first(&self.acted(view), false) {
                    Some(why) => format!("Asks first, as {why}."),
                    None => format!("Puts the text in {place} and {ends}. {then}"),
                };
                ("Put in pane", line)
            }
            Do::Send => {
                let line = match self.asks_first(&self.acted(view), true) {
                    Some(why) => format!("Asks first, as {why}."),
                    None if self.session == Some(Session::Working) => {
                        "Puts the text in Claude's box and presses Enter. Claude is still working, so it waits there.".into()
                    }
                    None if self.on_claude() => "Puts the text in Claude's box and presses Enter, so Claude starts on it.".into(),
                    None => format!("Puts the text in {} and presses Enter there.", self.cap.cmd),
                };
                ("Send now", line)
            }
            Do::Copy if matches!(view, View::Ask { .. }) => ("Copy", "Copies the text into a tmux buffer and comes back here.".into()),
            Do::Copy => ("Copy", "Copies the text. This panel stays open.".into()),
            Do::Prompt => ("Write it as a prompt", paid(self.costs(|r| r.as_prompt(self.chosen())))),
            Do::Again if matches!(view, View::Reuse { .. }) => {
                let (sends, hidden) = self.reuse.as_ref().map_or_else(Default::default, |r| {
                    let n = r.secrets();
                    (self.reuse_sends(&r.here, n), n)
                });
                let (name, does) = if self.reuse.as_ref().is_some_and(Reuse::asked) {
                    ("Try again", "Replaces these changes.")
                } else {
                    ("Ask Claude", "Finds more words that change, and yours stay.")
                };
                let says = format!("{does} {sends} {}", COST.1);
                (name, paid((short(&self.reuse_model(), COST.0, hides(hidden)), says)))
            }
            Do::Again => ("Write it again", paid(self.costs(|_| {}))),
            Do::Change => {
                let asks = "Asks what should change, then Claude writes the text again.";
                let (line, says) = self.costs(|r| r.change("", ""));
                ("Change it", paid((line, format!("{asks} {says}"))))
            }
            Do::Edit if matches!(view, View::Answer { .. }) && self.run.as_ref().is_some_and(|r| r.ready.is_none()) => (
                "Edit it here",
                "Puts your question and the start of the answer in the writing box. No paid call.".into(),
            ),
            Do::Edit => (
                "Edit it here",
                "Puts the text in the writing box, for you to change yourself. No paid call.".into(),
            ),
            Do::Reuse if self.goes_on(&acted(view)) => {
                let name = if self.fixed().is_some() { "Make reusable" } else { "Reuse it" };
                (name, "Opens your changes again, which are not finished. Nothing is sent.".into())
            }
            Do::Reuse => {
                let hidden = self.secrets_in(acted(view));
                let sends = self.reuse_sends(&self.written_in(), hidden);
                let mut says = format!("{sends} You check each change. {}", COST.1);
                let fixed = self.fixed().is_some();
                if fixed {
                    says.push_str(" The saved one stays as it is.");
                }
                let name = if fixed { "Make reusable" } else { "Reuse it" };
                (name, paid((short(&self.reuse_model(), COST.0, hides(hidden)), says)))
            }
            Do::Name if self.edits().is_some() => ("Next: save it", "You can give it another name there. Nothing is sent.".into()),
            Do::Name if self.reuse.as_ref().is_some_and(Reuse::changes) => {
                ("Next: name it", "All else is your own words. Nothing is sent.".into())
            }
            Do::Name => (
                "Save without places",
                "Asks for a name. The template gives this same text every time.".into(),
            ),
            Do::Correct => {
                let sel = if let View::Reuse { sel, .. } = view { *sel } else { 0 };
                let edit = self.reuse.as_ref().and_then(Reuse::plan).and_then(|p| p.edits.get(sel));
                let line = match edit {
                    Some(e) if e.typed.is_some() => "Opens it with the words you left there.".into(),
                    Some(e) if e.kind == reuse::Kind::Hidden => format!("Opens \"{}\": its name and its question.", spaced(&e.new)),
                    Some(e) if e.kind == reuse::Kind::Place => {
                        format!("Opens \"{}\": its name and its question, or take it back.", spaced(&e.new))
                    }
                    _ => "Opens the picked change: other words, or take it back.".into(),
                };
                ("Correct it", line)
            }
            Do::Keep => {
                let edit = self.reuse.as_ref().and_then(Reuse::edit);
                let name = self.boxes().map(|b| b.text(0)).unwrap_or_default();
                let line = match edit.map(|e| e.kind) {
                    Some(reuse::Kind::Wording) => "Puts these words in your text. Nothing is sent.",
                    _ if edit.is_some_and(|e| e.folder) || ["folder", "project", "branch"].contains(&name) => {
                        "Keeps this place. The pane you use it in fills it, so \"Starts with\" is not used."
                    }
                    _ => "Keeps this place. \"Starts with\" is for a value that is right in every project.",
                };
                let name = if edit.is_none_or(|e| e.on) { "Keep" } else { "Put back in" };
                (name, line.into())
            }
            Do::Drop => {
                let edit = self.reuse.as_ref().and_then(Reuse::edit);
                let name = if edit.is_none_or(|e| e.on) { "Take back" } else { "Leave it out" };
                let stays = if edit.is_some_and(|e| e.saved.is_some() && e.on) {
                    "What it starts with stays there as text."
                } else {
                    "Your own words stay there."
                };
                let typed = self.boxes().is_some_and(Boxes::touched);
                let back = if typed { " ^Z brings back what you typed." } else { "" };
                (name, format!("{stays}{back}"))
            }
            Do::Both => {
                let free = if let View::Taken { free, .. } = view {
                    free.name.as_str()
                } else {
                    ""
                };
                ("Keep both", format!("Saves the new one as {free}."))
            }
            Do::Over => {
                let name = if let View::Taken { id, .. } = view { id.name.as_str() } else { "" };
                (
                    "Replace the old one",
                    format!("Saves the new one as {name}. The old one is gone then."),
                )
            }
            Do::Delete => {
                let picked = self.saved.as_ref().filter(|_| *view == View::Saved).and_then(List::selected);
                let line = match (picked, &self.templates) {
                    (Some(Item::Template(s)), Some(dir)) if s.form.is_err() => {
                        let what = if s.seen.is_ok() {
                            "Shows what it holds and asks first"
                        } else {
                            "Can't delete it from here"
                        };
                        format!("{what}. Its file is {}.", crate::store::shown(&s.id.file(dir)))
                    }
                    _ => "Deletes it from the saved prompts. Asks first.".into(),
                };
                ("Delete", line)
            }
            Do::No => match view {
                View::Ask {
                    what: Asked::Refused { lost, .. },
                    ..
                } => {
                    let to = if *lost {
                        "Back to the panel."
                    } else {
                        "Back to your text, which is kept there."
                    };
                    (buttons::BACK, format!("{to} Nothing is sent."))
                }
                View::Ask { what: Asked::Words, .. } => (buttons::NO, "Your words stay in the box.".into()),
                View::Ask { what: Asked::NoRefs, .. } => (buttons::NO, "They all stay.".into()),
                _ => (buttons::NO, "Nothing is sent.".into()),
            },
            Do::Yes => match view {
                View::Ask {
                    what: Asked::Lines { send: true, .. },
                    ..
                } => ("Yes, run them", "Puts the text in the pane and presses Enter.".into()),
                View::Ask {
                    what: Asked::Refused { verb, front, risk, .. },
                    ..
                } => {
                    let (name, enter) = match *verb {
                        "send" => ("Send it anyway", "presses Enter"),
                        _ => ("Put it in anyway", "presses no Enter"),
                    };
                    let asks = if risk.is_some() { "Asks once more. " } else { "" };
                    let place = if front.is_empty() || claude_cmd(front) { "the pane" } else { front };
                    (name, format!("{asks}Puts the text in {place} and {enter}."))
                }
                View::Ask {
                    what: Asked::Anyway { verb: "send", .. },
                    ..
                } => ("Yes, send it", "Puts the text in the pane and presses Enter.".into()),
                View::Ask { what: Asked::Words, .. } => ("Yes, use this text", "Your words in the box are gone then.".into()),
                View::Ask { what: Asked::NoRefs, .. } => ("Yes, take them out", "The files themselves stay.".into()),
                _ => ("Yes, put it in", "Puts the text in the pane and presses no Enter.".into()),
            },
            Do::Stay => (buttons::NO, "Nothing is deleted.".into()),
            Do::Gone => ("Yes, delete it", "It is gone then, and can't be brought back.".into()),
            Do::Save if self.on_whom() => {
                let what = self.saves_edit().unwrap_or_else(|| "Saves a new template.".into());
                (
                    "Save",
                    format!("{what} Space or a click on \"For\" switches between every project and only this pane's."),
                )
            }
            Do::Save if self.edits().is_some() => ("Save", self.saves_edit().unwrap_or_default()),
            Do::Save if self.fixed().is_some() => (
                "Save",
                "Saves a new template and opens it to fill in. Asks first when the name is taken.".into(),
            ),
            Do::Save if self.fills_next() => {
                let line = "Saves a new template and opens it to fill in. Your text stays in the earlier prompts.";
                ("Save", line.into())
            }
            Do::Save => ("Save", "Saves a new template and goes back to your text.".into()),
            Do::Place => ("Add a place", "You pick the words that change. Nothing is sent.".into()),
            Do::Pick => {
                let n = match view {
                    View::Words { from, to, .. } => {
                        let at = self.picks().and_then(|p| p.at(*from, *to));
                        let plan = self.reuse.as_ref().and_then(Reuse::plan);
                        at.zip(plan).map_or(1, |(at, p)| p.picks(&at).len())
                    }
                    _ => 1,
                };
                let how = "Click the first word and the last one, or use the arrows, with Shift to take more words.";
                let then = match n {
                    0 | 1 => "Then you give it a name.".into(),
                    n => format!("They are there {n} times, and each becomes this place. Then you name it."),
                };
                ("Make it a place", format!("{how} {then}"))
            }
            Do::Answer(i) => ("", paid(self.answer_line(i))),
            Do::Quick(i) => match QUICK.get(i) {
                Some((name, q)) => (name, paid(self.costs_of(&self.explain_run(q, name)))),
                None => (OWN_WORDS, FREE.into()),
            },
            Do::This(i) => (self.kinds()[i].name, "It holds for one text.".into()),
            Do::Say => {
                let kind = if let View::Input { kind, .. } = view {
                    *kind
                } else {
                    InputKind::Explain
                };
                match kind {
                    InputKind::Other => ("Answer", paid(self.answer_costs())),
                    InputKind::Change => ("Change it", paid(self.costs(|r| r.change("", "")))),
                    InputKind::Explain => ("Ask", paid(self.costs_of(&self.explain_run("", "")))),
                    InputKind::FollowUp => ("Ask", paid(self.costs(|r| r.follow(String::new())))),
                }
            }
            Do::Follow => ("Ask more", FREE.into()),
            Do::TakeOut => (
                "Take it out",
                "Takes the picked one out of the basket. The file itself stays.".into(),
            ),
            Do::TakeAll => (
                "Take all out",
                "Asks first, then empties the basket. The files themselves stay.".into(),
            ),
            Do::Cancel => ("Cancel", "Stops the call, which may be paid already. With keys: esc.".into()),
            Do::Retry => ("Try again", paid(self.costs(|_| {}))),
            Do::Return => {
                let back = self.busy_back.as_ref();
                let name = match back {
                    _ if matches!(view, View::Error { cure: Cure::Elsewhere, .. }) => buttons::BACK,
                    None
                    | Some(
                        View::Compose
                        | View::Input {
                            kind: InputKind::Change, ..
                        },
                    ) => "Change my words",
                    Some(View::Input {
                        kind: InputKind::Other, ..
                    }) => "Change my answer",
                    Some(View::Input { .. }) => "Change my question",
                    Some(View::Question { .. }) => "Back to the question",
                    _ => buttons::BACK,
                };
                (name, format!("Goes back to {}. Nothing is sent.", super::view::named(back)))
            }
            Do::More => {
                let names: Vec<_> = self.more(view).iter().map(|b| b.name.trim_end_matches('…')).collect();
                ("More", format!("{}.", names.join(", ")))
            }
        };
        let twice = self.takes_two(act, view);
        let opens = act == Do::More;
        Button {
            act,
            name,
            now,
            line,
            whole,
            twice,
            opens,
        }
    }

    /// Whether a click on `act` while it is not lit only lights it, so that its line is read first: it pays,
    /// sends, deletes or writes over something. It asks what the press does and not where it stands, and each
    /// new one has to answer here.
    fn takes_two(&self, act: Do, view: &View) -> bool {
        match act {
            // they start a paid call
            Do::Reuse => !self.goes_on(&acted(view)),
            Do::Write | Do::Fix | Do::Prompt | Do::Again | Do::Retry => true,
            Do::Answer(i) => self.answer_pays(i),
            Do::Quick(i) => i < QUICK.len(),
            Do::Say => match view {
                View::Input {
                    kind: InputKind::Other, ..
                } => self.run.as_ref().is_some_and(|r| r.ahead.is_empty()),
                _ => true,
            },
            // what it sends may run at once. Claude's own box is what the panel is for
            Do::Send => !self.on_claude(),
            // each answers a question before something is sent, dropped or taken out
            Do::Yes => true,
            Do::Gone | Do::TakeOut | Do::Over => true,
            Do::Save => self.edits().is_some() && self.reuse.as_ref().is_some_and(|r| r.over().is_some()),
            // these put a text where it can still be changed, or copy it
            Do::Put | Do::AsIs | Do::Copy | Do::Edit => false,
            // these ask first
            Do::Delete | Do::TakeAll => false,
            // these open a view
            Do::Change | Do::More | Do::Correct | Do::Name | Do::Place | Do::Kind | Do::Refs | Do::Settings => false,
            Do::Question | Do::Reopen | Do::Saved | Do::Ask | Do::Open | Do::Use | Do::Rework | Do::Asked | Do::Follow => false,
            // these change what the next press takes away again
            Do::Keep | Do::Drop | Do::Pick | Do::Both | Do::Explore | Do::Model | Do::This(_) => false,
            Do::No | Do::Stay | Do::Return | Do::Cancel | Do::Back => false,
        }
    }

    /// What "Save" does with a saved template that is edited, by its name and whom it is for.
    fn saves_edit(&self) -> Option<String> {
        let was = self.edits()?;
        Some(match self.reuse.as_ref()?.over() {
            Some(id) => format!("Saves {} and goes back to the list.", id.name),
            None => format!("Saves a second template. {} stays as it is.", was.title()),
        })
    }

    /// The model of the call on screen.
    pub fn asks(&self) -> &str {
        self.run.as_ref().map_or("", |r| r.model.as_str())
    }

    /// Whether Claude can change the text on screen: it wrote it, so its call can go on.
    fn changes(&self) -> bool {
        self.run.as_ref().is_some_and(|r| matches!(r.flow, Flow::Write { .. }))
    }

    /// The buttons under `view`, the main one first, none on a view without a row.
    pub fn buttons(&self, view: &View) -> Vec<Button<Do>> {
        let one = matches!(view, View::Result { .. });
        let row: &[Do] = match view {
            View::Reuse { .. } if self.edits().is_some() && !self.reuse.as_ref().is_some_and(Reuse::changes) => &[Do::Place, Do::Name],
            // Claude has nothing to do with the changes to a saved template
            View::Reuse { .. } if self.edits().is_some() => &[Do::Name, Do::Correct, Do::Place],
            View::Reuse { .. } if self.reuse.as_ref().is_some_and(Reuse::changes) => &[Do::Name, Do::Correct, Do::Place, Do::Again],
            View::Change
                if self
                    .reuse
                    .as_ref()
                    .and_then(Reuse::edit)
                    .is_some_and(|e| e.kind == reuse::Kind::Hidden) =>
            {
                &[Do::Keep]
            }
            View::Change => &[Do::Keep, Do::Drop],
            View::Name => &[Do::Save],
            View::Words { .. } => &[Do::Pick],
            View::Taken { .. } => &[Do::Both, Do::Over],
            View::Delete { .. } => &[Do::Stay, Do::Gone],
            View::Ask { what: Asked::Goes(_), .. } => &[Do::Put, Do::Send],
            View::Ask {
                what: Asked::Refused { text: None, .. },
                ..
            } => &[Do::No, Do::Copy],
            View::Ask {
                what: Asked::Refused { .. },
                ..
            } => &[Do::No, Do::Copy, Do::Yes],
            View::Ask { .. } => &[Do::No, Do::Yes],
            View::Reuse { .. } if self.fixed().is_some() => &[Do::Place, Do::Again],
            View::Reuse { .. } => &[Do::Place, Do::Name, Do::Again],
            View::Result { .. } | View::Steps { .. } if self.picked() => &[Do::Prompt, Do::Copy, Do::Put, Do::More],
            View::Result { .. } | View::Steps { .. } if self.changes() && one => &[Do::Put, Do::Send, Do::Change, Do::Reuse, Do::More],
            View::Result { .. } | View::Steps { .. } if self.changes() => &[Do::Put, Do::Send, Do::Change, Do::More],
            View::Result { .. } if self.fixed().is_some() => &[Do::Put, Do::Reuse, Do::Delete, Do::More],
            View::Result { .. } if one => &[Do::Put, Do::Send, Do::Reuse, Do::More],
            View::Result { .. } | View::Steps { .. } | View::Fill => &[Do::Put, Do::Send, Do::More],
            View::Compose if self.lists() && !commands::looks(&self.draft, self.there()) => &[Do::Open, Do::Write],
            View::Compose if self.lists() => &[Do::Open],
            // a box over an answer goes back there
            View::Compose if self.compose_back.is_some() => &[Do::Write, Do::More],
            View::Compose if self.asked.is_some() => &[Do::Write, Do::More, Do::Question],
            View::Compose if self.past.is_some() => &[Do::Write, Do::More, Do::Reopen],
            View::Compose => &[Do::Write, Do::More],
            View::Saved => match self.saved.as_ref().and_then(List::selected) {
                Some(Item::Template(s)) if self.unfinished.as_ref().is_some_and(|f| f.changes(&s.id)) => &[Do::Rework, Do::Use, Do::Delete],
                Some(Item::Template(s)) if s.form.is_ok() => &[Do::Use, Do::Rework, Do::Delete],
                Some(Item::Template(_)) => &[Do::Delete],
                Some(Item::Entry(k)) if k.entry.is_ok() => &[Do::Use, Do::Asked, Do::Delete],
                Some(Item::Entry(_)) => &[Do::Delete],
                None => &[],
            },
            View::Entry { .. } => &[Do::Use],
            View::Waiting { .. } if self.waits_on().is_some() => &[Do::Open],
            View::Doing | View::Waiting { .. } => &[Do::Back],
            View::Busy => &[Do::Cancel],
            View::Input { .. } => &[Do::Say],
            View::Answer { .. } if self.run.as_ref().is_some_and(|r| r.ready.is_some()) => &[Do::Put, Do::Send, Do::Follow, Do::More],
            View::Answer { .. } => &[Do::Follow, Do::More],
            View::Basket { .. } if self.basket.len() > 1 => &[Do::TakeOut, Do::TakeAll],
            View::Basket { .. } if self.basket.len() == 1 => &[Do::TakeOut],
            View::Error { cure: Cure::Elsewhere, .. } => &[Do::Return],
            View::Error { .. } => &[Do::Retry, Do::Return],
            _ => &[],
        };
        row.iter().map(|act| self.button(*act, view)).collect()
    }

    /// What More on `view` holds.
    pub fn more(&self, view: &View) -> Vec<Button<Do>> {
        if *view == View::Compose {
            let all = [
                Do::Saved,
                Do::Ask,
                Do::Reopen,
                Do::Fix,
                Do::AsIs,
                Do::Explore,
                Do::Kind,
                Do::Model,
                Do::Refs,
                Do::Settings,
            ];
            let there = |a: &Do| match a {
                Do::Refs => !self.basket.is_empty(),
                // a box over an answer goes back there. Its commands start these two
                Do::Saved | Do::Ask => self.compose_back.is_none(),
                // the button beside More is the question's then
                Do::Reopen => self.compose_back.is_none() && self.asked.is_some() && self.past.is_some(),
                _ => true,
            };
            return all.into_iter().filter(there).map(|act| self.button(act, view)).collect();
        }
        if let View::Answer { .. } = view {
            return [Do::Copy, Do::Edit, Do::Settings].map(|act| self.button(act, view)).into();
        }
        let picked = self.picked();
        let all = [
            (!picked).then_some(Do::Copy),
            matches!(view, View::Result { .. } | View::Fill).then_some(Do::Edit),
            (matches!(view, View::Result { .. }) && !picked).then_some(Do::Place),
            picked.then_some(Do::Change),
            self.run.is_some().then_some(Do::Again),
            (picked || self.fixed().is_some()).then_some(Do::Send),
            Some(Do::Settings),
        ];
        all.into_iter().flatten().map(|act| self.button(act, view)).collect()
    }

    /// The button that Enter presses now, on a row or in More.
    pub fn on_lit(&self) -> Option<Button<Do>> {
        if self.last.lit.is_some() {
            return None;
        }
        let (all, at) = match &self.view {
            View::More { sel, back } => (self.more(back), *sel),
            v => (self.buttons(v), self.lit),
        };
        all.into_iter().nth(at)
    }

    fn act_lit(&self) -> Option<Do> {
        self.on_lit().map(|b| b.act)
    }

    /// What Enter does now, for the key line: the lit button's name, or that it answers. A long name has a short word
    /// here, as the lit row says the rest and a phone's line has room for 14 letters beside the help key and esc.
    pub fn enter_does(&self) -> String {
        if let Some(word) = self.last.lit_word() {
            return word.to_lowercase();
        }
        if matches!(self.view, View::Question { .. }) {
            return "answer".into();
        }
        let Some(b) = self.on_lit() else { return String::new() };
        let name = match b.act {
            _ if matches!(self.view, View::More { .. }) => "pick",
            Do::Write => "write",
            Do::Question | Do::Reopen => "open it",
            Do::Prompt => "write it",
            Do::Name if self.edits().is_none() => "name it",
            Do::Over => "replace it",
            _ => b.name.strip_prefix("Yes, ").unwrap_or(b.name),
        };
        let mut rest = name.chars();
        rest.next().map(|c| c.to_lowercase().chain(rest).collect()).unwrap_or_default()
    }

    fn row_key(&mut self, code: KeyCode, here: View) {
        self.view = here;
        let n = self.buttons(&self.view).len();
        if n == 0 {
            return;
        }
        if let Some(lit) = buttons::moved(code, self.lit, n) {
            self.lit = lit;
        } else if let Some(act) = self.act_lit() {
            self.act_on(act, self.view.clone());
        }
    }

    fn more_key(&mut self, k: KeyEvent) {
        self.note = None;
        let act = self.act_lit();
        let View::More { sel, back } = &mut self.view else { return };
        if k.code == KeyCode::Enter
            && let Some(act) = act
        {
            // a setting changes and More stays
            match act {
                Do::Explore => return self.toggle_explore(),
                Do::Model => return self.picked = Some((self.picked.unwrap_or(self.model) + 1) % MODELS.len()),
                Do::Settings => {
                    self.popped = true;
                    if let Err(why) = crate::settings::over_this_pane() {
                        self.say(Level::Error, format!("the settings did not open: {why}"));
                    }
                    return;
                }
                _ => {}
            }
            let back = (**back).clone();
            return self.act_on(act, back);
        }
        if k.code == KeyCode::Esc {
            return self.view = (**back).clone();
        }
        let (at, back) = (*sel, back.clone());
        let sel = listed(k.code, at, self.more(&back).len());
        self.view = View::More { sel, back };
    }

    /// How many secrets "Reuse it" hides in `text`, searched once for each text.
    fn secrets_in(&self, text: String) -> usize {
        let mut last = self.searched.borrow_mut();
        if last.0 != text {
            let n = reuse::hidden(&text);
            *last = (text, n);
        }
        last.1
    }

    /// The text a button on `view` acts on.
    fn acted(&self, view: &View) -> String {
        match (view, &self.fill) {
            (View::Fill, Some(f)) => f.text(),
            // the prompt is what goes elsewhere; without one, the last answer
            (View::Answer { .. }, _) => {
                let last = |r: &Run| r.log.iter().rfind(|(you, _)| !you).map(|l| l.1.clone());
                let text = self.run.as_ref().and_then(|r| r.ready.clone().or_else(|| last(r)));
                text.unwrap_or_default()
            }
            _ => acted(view),
        }
    }

    /// Does `act` on the text or the step of `here`: a result, its steps, or a template's answers.
    fn act_on(&mut self, act: Do, here: View) {
        let text = self.acted(&here);
        let no_cmd = matches!(&here, View::Steps { items, sel, .. } if items[*sel].cmd.is_empty());
        self.view = here;
        self.acts += 1;
        match act {
            Do::Put | Do::Send | Do::Copy | Do::Edit if self.view == View::Fill && !self.uses_fill(act) => {}
            Do::Put | Do::Send if no_cmd => self.say(Level::Info, "this step is done outside the terminal"),
            Do::Put => self.goes(text, false, self.view.clone()),
            Do::Send => self.goes(text, true, self.view.clone()),
            Do::No => self.ask_no(),
            Do::Yes => self.ask_yes(),
            Do::Copy if matches!(self.view, View::Ask { .. }) => self.refused_out("copy", unasked(self.view.clone())),
            Do::Copy => self.copy_out(&text),
            Do::Saved => {
                self.saved = None;
                self.open_saved(None);
            }
            Do::Question => {
                let p = self.asked.take();
                self.reopen(p, View::Question { sel: 0, scroll: None })
            }
            Do::Reopen => {
                let p = self.past.take();
                self.reopen(p, View::Answer { scroll: usize::MAX })
            }
            Do::Use => self.use_saved(),
            Do::Rework => self.rework(),
            Do::Asked => self.view = View::Entry { scroll: 0 },
            Do::Back => self.view = View::Compose,
            Do::Ask => {
                // while the person picks a question (#1000)
                self.look_ahead();
                self.view = View::ExplainAsk { sel: 0 };
            }
            Do::Reuse if self.goes_on(&text) => self.go_on_with(),
            Do::Reuse => {
                self.reuse = Some(self.new_reuse(&text));
                self.ask_reuse();
            }
            Do::Correct => {
                let View::Reuse { sel, .. } = self.view else { return };
                if self.reuse.as_mut().is_some_and(|r| r.open(sel)) {
                    (self.view, self.lit) = (View::Change, 0);
                } else {
                    self.say(Level::Info, "this was left out, so there is nothing to correct");
                }
            }
            Do::Keep | Do::Drop => self.close_change(act == Do::Keep),
            Do::Name => self.view = View::Name,
            Do::Save => self.save_named(None),
            Do::Both | Do::Over => {
                let View::Taken { id, there, free } = &self.view else { return };
                let (id, there, free) = (id.clone(), there.clone(), free.clone());
                let Some(mut f) = self.reuse.as_ref().and_then(Reuse::form) else {
                    return;
                };
                // what Save asks before it looks for the name was answered on the way here
                let (to, yes) = match act {
                    Do::Over => (id, About::Replace(there)),
                    _ => (free, About::Secret),
                };
                (f.name, f.owner) = (to.name, to.owner);
                self.save_new(f, Some(&yes));
            }
            Do::Delete => {
                let what = match (&self.fill, self.saved.as_ref().and_then(List::selected)) {
                    (Some(f), _) => Ok(Doomed {
                        key: Key::Template(f.id().clone()),
                        seen: f.file().into(),
                        text: f.text(),
                    }),
                    (None, Some(item)) => item.doomed(),
                    (None, None) => return,
                };
                match what {
                    Ok(what) => {
                        let back = Box::new(self.view.clone());
                        (self.view, self.lit) = (View::Delete { back, what, scroll: 0 }, 0);
                    }
                    Err(why) => self.say(Level::Error, format!("not deleted: {why}")),
                }
            }
            Do::Stay => self.keep_saved(),
            Do::Gone => {
                let View::Delete { what, .. } = &self.view else { return };
                self.delete_saved(&what.clone());
            }
            Do::Place => {
                if self.goes_on(&text) {
                    self.go_on_with();
                } else if !matches!(self.view, View::Reuse { .. }) {
                    match self.new_reuse(&text).by_hand() {
                        Ok(r) => self.reuse = Some(r),
                        Err(why) => return self.say(Level::Warn, why),
                    }
                }
                self.pick_words(0);
            }
            Do::Pick => self.picked_words(),
            Do::Again if matches!(self.view, View::Reuse { .. }) => self.ask_reuse(),
            Do::Prompt => {
                self.round(self.view.clone());
                let chosen = self.chosen();
                if let Some(r) = self.run.as_mut() {
                    r.as_prompt(chosen);
                }
                (self.out, self.compose_back) = (OutType::Prompt, None);
                self.busy(self.view.clone());
            }
            Do::Again => {
                self.round(self.view.clone());
                self.busy(self.view.clone());
            }
            Do::Change => self.open_box(InputKind::Change, self.view.clone()),
            Do::Edit if self.other_words() && !self.is_in_box(&self.for_box()) => self.asks_now(Asked::Words, self.view.clone()),
            Do::Edit => self.edit(),
            Do::Follow => self.open_box(InputKind::FollowUp, View::Answer { scroll: usize::MAX }),
            Do::TakeOut => {
                let View::Basket { sel } = self.view else { return };
                let mut keep = self.basket.clone();
                keep.remove(sel);
                self.keep_refs(keep, sel);
            }
            Do::TakeAll => self.asks_now(Asked::NoRefs, self.view.clone()),
            Do::Answer(i) => self.answer_row(i),
            Do::Quick(i) => match QUICK.get(i) {
                Some((shown, q)) => self.explain(q, shown, self.view.clone()),
                None => self.open_box(InputKind::Explain, self.view.clone()),
            },
            Do::This(i) => self.out = self.kinds()[i].out,
            Do::Cancel => self.cancel(),
            Do::Retry => self.retry(),
            Do::Return => self.no_answer(),
            Do::Open if matches!(self.view, View::Waiting { .. }) => {
                if let Some(Ok(p)) = self.waits_on() {
                    self.opens = Some(Box::new(p.clone()));
                    self.exit();
                }
            }
            Do::Open => {
                let row = self.commands().map(|(sel, all)| all[sel]);
                match row {
                    None => self.open_found(),
                    Some(Row::AsIs) => self.goes(self.draft.clone(), false, View::Compose),
                    Some(Row::Command(c)) => match c.runs {
                        Runs::Last => self.open_last(),
                        Runs::Doing | Runs::Waiting => {
                            self.leave_box();
                            self.view = if matches!(c.runs, Runs::Doing) {
                                View::Doing
                            } else {
                                View::Waiting { sel: 0 }
                            };
                            self.agents = self.live.then(Agents::start);
                        }
                        Runs::History => {
                            self.draft = commands::to_search();
                            self.cur = self.draft.len();
                        }
                        Runs::Press(act) => {
                            self.leave_box();
                            self.act_on(act, View::Compose);
                        }
                    },
                }
            }
            // a command is not written by accident: its list offers that once more
            Do::Write if self.list.is_none() && !self.named().is_empty() => self.open_list(),
            Do::Write => self.write(),
            Do::Fix => self.fix(),
            Do::AsIs if self.draft.trim().is_empty() => self.say(Level::Warn, "type something first"),
            Do::AsIs if self.basket.is_empty() => self.goes(self.draft.clone(), false, View::Compose),
            Do::AsIs => self.send_basket(),
            Do::Kind => {
                let sel = self.kinds().iter().position(|x| x.out == self.out).unwrap_or(0);
                self.view = View::Kinds { sel };
            }
            Do::Refs => self.view = View::Basket { sel: 0 },
            // the box sends its line itself
            Do::Say => {}
            // More does these itself, as it stays open
            Do::Explore | Do::Model | Do::Settings => {}
            Do::More => {
                self.view = View::More {
                    sel: 0,
                    back: Box::new(self.view.clone()),
                }
            }
        }
    }

    /// What "Edit it here" puts in the box.
    fn for_box(&self) -> String {
        match self.view {
            View::Answer { .. } => self.answers_draft().map_or_else(String::new, |d| d.0),
            _ => self.acted(&self.view),
        }
    }

    fn edit(&mut self) {
        match self.view {
            View::Answer { scroll } => self.prefill(scroll),
            _ => self.edit_here(self.for_box()),
        }
    }

    /// The text on screen as a draft in Compose.
    fn edit_here(&mut self, text: String) {
        // the history may not have a filled text, as its write can fail, so a cut one could lose the answers
        let n = text.chars().count();
        if self.view == View::Fill && n > MAX_DRAFT {
            return self.say(
                Level::Warn,
                format!("not edited: the box holds {MAX_DRAFT} characters and this text has {n}"),
            );
        }
        // the history may not have the answers typed into a template, as its write can fail and old
        // entries go: the draft made of them is unsent text
        let typed = self.fill.take().is_some_and(|f| f.boxes.touched());
        let same = self.is_in_box(&text);
        (self.entry, self.saved) = (None, None);
        (self.draft, self.cur) = (String::new(), 0);
        let n = put(&mut self.draft, &mut self.cur, &text);
        if !typed && !same {
            self.filled = self.draft.clone();
        }
        self.cap_note(n);
        self.end_run();
        self.view = View::Compose;
    }

    /// Only the arrows, Tab and Enter act: a list a slip of Tab opened changes nothing by itself.
    fn kinds_key(&mut self, k: KeyEvent, sel: usize) {
        let all = self.kinds();
        let sel = match k.code {
            KeyCode::Esc => return self.view = View::Compose,
            KeyCode::Enter => return self.act_on(Do::This(sel), View::Compose),
            c => listed(c, sel, all.len()),
        };
        self.view = View::Kinds { sel };
    }

    /// Explore first on or off. Refused for a window whose folder is not
    /// the one it shows (#433's rule), or that has none.
    fn toggle_explore(&mut self) {
        if self.explore {
            self.explore = false;
            return self.say(Level::Info, "explore off: the write reads the screen only");
        }
        match self.explore_dir() {
            Ok(dir) => {
                self.explore = true;
                self.say(Level::Info, format!("explore on: the write may read files under {}", dir.display()))
            }
            Err(why) => self.say(Level::Warn, format!("explore refused: {why}")),
        }
    }

    /// The pane's work folder by the shared rule (#1354). A live capture always
    /// fills it, so empty means a capture with no folder.
    fn work_dir(&self) -> &str {
        &self.cap.work.dir
    }

    /// The folder an exploring write or Explain may read: the repo of the pane's work folder,
    /// or that folder outside one, in a local window and one request.rs would start
    /// a call on; else why not, for the user.
    fn explore_dir(&self) -> Result<PathBuf, String> {
        let work = self.pane_folder()?;
        let root = self.explore_root.get_or_init(|| {
            let dir = toplevel(work, REPO_BUDGET).unwrap_or_else(|| work.to_string());
            let dir = PathBuf::from(dir);
            read_dir_ok(&dir).map(|()| dir)
        });
        root.clone()
    }

    /// The pane's work folder when it is this machine's, else why it is not known, for the user.
    pub fn pane_folder(&self) -> Result<&str, String> {
        if !self.local {
            return Err(format!(
                "{} may run on another machine, so its folder is not the one shown",
                self.cap.cmd
            ));
        }
        let work = self.work_dir();
        if work.is_empty() {
            return Err("tmux gives no folder for this pane".into());
        }
        Ok(work)
    }

    /// What a call for `flow` may spend reading the pane's folder, or None when it reads
    /// none: a write with the toggle on, under the explore caps; an Explain, which needs no
    /// toggle, by the panel's effort (#1647, #1666). Fix never reads.
    fn read_caps(&self, flow: &Flow) -> Option<(f64, Duration)> {
        match flow {
            Flow::Write { .. } => self.explore.then_some((EXPLORE_BUDGET_USD, EXPLORE_TIMEOUT)),
            Flow::Explain => explain_caps(self.effort),
            _ => None,
        }
    }

    /// A call that reads the pane's folder: one [`App::read_caps`] gives caps to, in a
    /// window local when the panel opened.
    pub fn explores(&self, flow: &Flow) -> bool {
        self.read_caps(flow).is_some() && self.explore_dir().is_ok()
    }

    /// What the call for `flow` may use: [`Profile::TEXT`], or for a call that explores a
    /// read-only one on the pane's folder under its [`App::read_caps`], per call; the
    /// viewer's ask reads its repo and the web under the owner's caps (#365 D7). An Explain
    /// that reads no files may cost what one at medium effort may (#3317).
    pub fn profile_for(&self, flow: &Flow) -> Profile {
        use super::ask::{BUDGET_USD, TIMEOUT};
        let caps = self.read_caps(flow).and_then(|caps| Some((caps, self.explore_dir().ok()?)));
        match (flow, caps) {
            (Flow::Ask(a), _) => Profile::read_only(a.repo.clone(), true, BUDGET_USD, TIMEOUT),
            (_, Some(((budget, timeout), dir))) => Profile::read_only(dir, false, budget, timeout),
            (Flow::Explain, None) => Profile {
                budget_usd: Some(EXPLORE_BUDGET_USD),
                ..Profile::TEXT
            },
            _ => Profile::TEXT,
        }
    }

    /// [`hint`], but for a call with caps of its own: a write's that explores and an ask's are fixed, an
    /// Explain's move only with the effort (#1666), and `@cockpit_panel_timeout` raises none. A write's
    /// esc leads back to the draft from any view a call starts on, and More is there; an
    /// Explain has no toggle, so its hint names none. An ask's esc leads back to the question (#3125).
    fn fail_hint(&self, f: &Fail) -> Option<String> {
        let capped = |flow: &&Flow| matches!(flow, Flow::Ask(_)) || self.explores(flow);
        if let Some(flow) = self.run.as_ref().map(|r| &r.flow).filter(capped)
            && matches!(f, Fail::Timeout | Fail::Budget { .. })
        {
            // the line above names the cap; this says what to do about it
            return Some(match flow {
                Flow::Explain => "Reading the folder caps each call.".into(),
                Flow::Ask(_) => "No setting changes a question's limits. Ask for less at once.".into(),
                _ => "\"Read the project files first\" caps each call. More in the box turns it off.".into(),
            });
        }
        let timeout = matches!(f, Fail::Timeout).then_some("A higher @cockpit_panel_timeout gives the next panel longer.");
        timeout.or_else(|| hint(f)).map(String::from)
    }

    /// The box holds words that the text on screen was not made from (#2900), and that are more than a
    /// copy of a text that was on screen: an edit or a send of that text keeps them or asks first.
    pub fn other_words(&self) -> bool {
        let from = match self.run.as_ref().map(|r| &r.flow) {
            Some(Flow::Write { draft, .. } | Flow::Fix { draft }) => Some(draft),
            // an earlier prompt has no run: its words stay
            _ => None,
        };
        // a search is done with once what it found is used
        let searched = self.entry.is_some() && self.by_search && commands::search(&self.draft).is_some();
        !searched && !self.kept_draft().trim().is_empty() && self.draft != self.filled && from != Some(&self.draft)
    }

    /// The box already holds what `text` would put there, so an edit of it loses nothing.
    fn is_in_box(&self, text: &str) -> bool {
        let mut new = String::new();
        put(&mut new, &mut 0, text);
        self.draft == new
    }

    fn need_draft(&mut self) -> bool {
        let empty = self.draft.trim().is_empty();
        if empty {
            self.say(Level::Warn, "nothing to write from yet, type a few words first");
        }
        !empty
    }

    fn write(&mut self) {
        if self.need_draft() {
            // a write is a run of its own: the answer behind a draft made from it is the last answer now
            self.compose_back = None;
            self.start(self.write_run(), View::Compose);
        }
    }

    fn fix(&mut self) {
        if self.need_draft() {
            self.compose_back = None;
            self.start(self.fix_run(), View::Compose);
        }
    }

    fn explain(&mut self, question: &str, shown: &str, back: View) {
        // the screen with the questions started it, unless an answer had that list since
        self.look_ahead();
        self.start(self.explain_run(question, shown), back);
    }

    fn write_run(&self) -> Run {
        self.new_run(self.write_flow(), vec![], vec![], ROUNDS_WRITE)
    }

    fn fix_run(&self) -> Run {
        self.new_run(Flow::Fix { draft: self.draft.clone() }, vec![], vec![], 0)
    }

    fn explain_run(&self, question: &str, shown: &str) -> Run {
        let turns = vec![Turn {
            role: Role::User,
            text: question.into(),
        }];
        self.new_run(Flow::Explain, turns, vec![(true, shown.into())], ROUNDS_EXPLAIN)
    }

    fn new_run(&self, flow: Flow, turns: Vec<Turn>, log: Vec<(bool, String)>, max: usize) -> Run {
        let model = route(&flow, self.chosen()).model;
        Run {
            flow,
            turns,
            rounds: 0,
            max,
            qstack: vec![],
            ahead: vec![],
            question: String::new(),
            options: vec![],
            log,
            ready: None,
            read: None,
            model,
            pending_turn: false,
            guessed_from: None,
            of: None,
        }
    }

    fn start(&mut self, run: Run, back: View) {
        self.end_run();
        self.before = None;
        self.run = Some(run);
        self.busy(back);
    }

    /// One more round on the written text of `from` begins, before anything of it is in the run.
    fn round(&mut self, from: View) {
        self.before = self.run.clone().map(|run| Before { view: from, run });
    }

    fn busy(&mut self, back: View) {
        self.busy_back = Some(back);
        self.view = View::Busy;
        self.lit = self.first_lit();
        self.pending = true;
        self.note = None;
        self.building = None;
        self.list_wait = self.list_out();
        if self.list_wait {
            return self.counted(None);
        }
        self.build();
    }

    /// Builds the pending call's envelope: here for a fixture whose repo block is
    /// known, else on a thread [`App::launch`] takes it from.
    fn build(&mut self) {
        let Some(r) = self.run.as_ref() else {
            return self.counted(None);
        };
        if !self.live && self.cap.repo.try_get().is_some() {
            // a fixture whose repo block is known: built here, its counts read at once
            let e = self.envelope(r);
            return self.counted(Some(&e));
        }
        // The repo block may still be in git's hands, up to REPO_BUDGET (#1342 amendment
        // 10), and a live panel reads its pane again before each call (amendment 9): the
        // envelope is built on a thread and launch() takes it (#1354).
        let left = r.max.saturating_sub(r.rounds);
        let (flow, turns, refs) = (r.flow.clone(), r.turns.clone(), self.write_refs(&r.flow));
        let (mut cap, live, pane) = (self.cap.clone(), self.live, self.pane.clone());
        let changes = self.changes_part(&flow);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // a pane tmux cannot read, or whose folder is not known (#2467), is not sent as it
            // was at open (#1376), named with no id (#1407)
            let read = if live { cap.refresh(&pane) } else { Ok(()) };
            let built = match read {
                Err(why) => Err(format!("{why}, so nothing was sent")),
                Ok(()) => Ok(build_refs(&flow, &cap, &turns, left, &refs, changes.as_ref())),
            };
            drop(tx.send(built))
        });
        self.building = Some(rx);
        self.counted(None);
    }

    /// What Busy says the call hid: an envelope's counts, or none until it is built.
    fn counted(&mut self, e: Option<&Envelope>) {
        self.sent = e.map_or_else(SentHidden::default, |e| SentHidden {
            screen: e.screen_hidden,
            repo: e.repo_hidden,
            talk: e.turns_hidden,
        });
    }

    /// What Busy says the call hid, split as the envelope counted it (#964): a
    /// key split by a direction control is the screen's or the repo block's,
    /// never the conversation's. An Ask's is its envelope's too (#965).
    pub fn sent_hidden(&self) -> SentHidden {
        self.sent
    }

    fn envelope(&self, r: &Run) -> Envelope {
        let (refs, changes) = (self.write_refs(&r.flow), self.changes_part(&r.flow));
        let left = r.max.saturating_sub(r.rounds);
        build_refs(&r.flow, &self.cap, &r.turns, left, &refs, changes.as_ref())
    }

    /// An Explain whose what-changed list is still being collected, inside Looks'
    /// own limit (#1633): its envelope waits for it. The list is taken here, as
    /// [`App::poll`] takes it, since the loop launches before it polls.
    fn list_out(&mut self) -> bool {
        let explain = self.run.as_ref().is_some_and(|r| r.flow == Flow::Explain);
        let Some(l) = self.changes.as_mut().filter(|_| explain) else {
            return false;
        };
        l.poll();
        l.waiting()
    }

    /// Explain's `<changes>` part (#1633): the list the panel draws, or not in when
    /// a collect started for this Explain gave none by Looks' limit. None for any
    /// other flow, with no collect (a pane on another machine), and for a list that
    /// can never be marked seen, which the panel does not draw either.
    fn changes_part(&self, flow: &Flow) -> Option<ChangesPart> {
        let l = self.changes.as_ref().filter(|_| *flow == Flow::Explain)?;
        let hidden = l.hidden();
        match l.shown() {
            Some((head, lines)) => Some(ChangesPart::Listed { head, lines, hidden }),
            None => l.not_in().then_some(ChangesPart::NotIn),
        }
    }

    /// The basket's refs as a Write names them (#365 child 5): as the pane's
    /// agent reads them (D4), and while the write explores, those outside the
    /// folder it may read marked as not read. Any other flow carries none.
    pub fn write_refs(&self, flow: &Flow) -> Vec<RefItem> {
        if !matches!(flow, Flow::Write { .. }) {
            return vec![];
        }
        let root = self.explores(flow).then(|| self.explore_dir().ok()).flatten();
        // named from the pane's cwd, where the agent resolves a ref, as an insert names it; the
        // work folder is only the root a write explores (#1342 amendment 15)
        ref_items(&self.basket, Path::new(&self.cap.path), self.claude, root.as_deref())
    }

    /// The basket, for `.basket`, when the text acted on is a written result
    /// that names every ref the write carried: the refs went with it, so
    /// cockpit-panel clears the basket once the paste lands, as after an insert. A
    /// result that leaves one out, a step, or a failed or cancelled write
    /// carries none, and the basket stays.
    fn written_basket(&self, back: &View, text: &str) -> Option<String> {
        let flow = &self.run.as_ref()?.flow;
        let refs = self.write_refs(flow);
        if refs.is_empty() || !matches!(back, View::Result { .. }) {
            return None;
        }
        if let Some(i) = unnamed(text, &refs) {
            // by its place: the basket's contents are never logged
            let n = refs.len();
            crate::out::err_line(format_args!(
                "cockpit-tui: the written result does not name ref {i} of {n} as given; the basket is kept"
            ));
            return None;
        }
        self.basket_text().ok()
    }

    /// The basket as a send carries it in `.basket`: the option's text, a gone
    /// ref's line included (review-534), else the refs held.
    fn basket_text(&self) -> Result<String, String> {
        match self.basket_raw.is_empty() {
            true => crate::basket::body(&self.basket),
            false => Ok(self.basket_raw.clone()),
        }
    }

    /// The system prompt, the user prompt and the model for the pending call.
    pub fn request_parts(&self) -> Option<(String, String, String)> {
        self.request_noted().map(|(parts, ..)| parts)
    }

    /// [`App::request_parts`], and for a write or an Explain (#1405) the
    /// [`prompts::files_hash`] of the prompt files this same call read, so a file
    /// edited after it does not change the hash (#711). `None` for any other flow.
    /// Called by the panel eval example, which CI compiles with --all-targets.
    pub fn request_hashed(&self) -> Option<((String, String, String), Option<String>)> {
        self.request_noted().map(|(parts, _, hash)| (parts, hash))
    }

    /// [`App::request_parts`], why a prompt override was not used, and the hash.
    #[allow(clippy::type_complexity)]
    fn request_noted(&self) -> Option<((String, String, String), Option<String>, Option<String>)> {
        self.request_with(None)
    }

    /// [`App::request_noted`] on the user prompt `built` when one is given: the
    /// envelope [`App::busy`] built off the UI thread.
    #[allow(clippy::type_complexity)]
    fn request_with(&self, built: Option<String>) -> Option<((String, String, String), Option<String>, Option<String>)> {
        let r = self.run.as_ref()?;
        let noted = |(t, n): (String, Option<String>)| (t, n, None);
        let (system, note, hash) = match &r.flow {
            Flow::Write { out, .. } => {
                let ctx = Ctx {
                    out: *out,
                    window: window_kind(&self.cap.cmd, self.cap.agent.is_some()),
                    bare_refs: self.write_refs(&r.flow).iter().any(|i| !i.mention),
                };
                let (t, n, h) = if self.explores(&r.flow) {
                    prompts::write_explore_noted(&ctx)
                } else {
                    prompts::write_noted(&ctx)
                };
                (t, n, Some(h))
            }
            Flow::Fix { .. } => noted(prompts::fix_noted()),
            Flow::Explain => {
                let (t, n, h) = if self.explores(&r.flow) {
                    prompts::explain_explore_noted()
                } else {
                    prompts::explain_noted()
                };
                (t, n, Some(h))
            }
            Flow::Ask(_) => noted(prompts::ask_code_noted()),
        };
        let prompt = built.unwrap_or_else(|| self.envelope(r).text);
        Some(((system, prompt, r.model.clone()), note, hash))
    }

    /// Forks the pending call, if there is one and its envelope is built: one still
    /// on its thread is asked for again on the loop's next pass, [`App::ticks`]
    /// waking it. An Explain's envelope is built once its list is in or Looks'
    /// limit is past (#1633), the loop waking it the same way.
    pub fn launch(&mut self, call: &Call) {
        if !self.pending {
            return;
        }
        if let Some(f) = self.refused.clone() {
            (self.pending, self.list_wait, self.building) = (false, false, None);
            return self.reply(Err(f));
        }
        if self.asks_reuse() {
            self.pending = false;
            let Some(sent) = self.reuse.as_ref().map(Reuse::sent) else { return };
            let (system, note) = prompts::reuse_noted();
            let p = Profile {
                timeout: Some(REUSE_TIMEOUT),
                ..Profile::TEXT
            };
            self.req = Some(Request::spawn_with(call, &p, &system, &sent, &self.reuse_model()));
            (self.started, self.timeout) = (Some(Instant::now()), REUSE_TIMEOUT);
            if let Some(n) = note {
                self.say(Level::Warn, n);
            }
            return;
        }
        if self.list_wait {
            if self.list_out() {
                return;
            }
            self.list_wait = false;
            self.build();
        }
        let built = match self.building.as_ref().map(|rx| rx.try_recv()) {
            None => None,
            Some(Err(std::sync::mpsc::TryRecvError::Empty)) => return,
            Some(Ok(Ok(e))) => {
                self.building = None;
                self.counted(Some(&e));
                Some(e.text)
            }
            Some(Ok(Err(line))) => {
                self.building = None;
                self.pending = false;
                crate::out::err_line(format_args!("cockpit-tui: {line}"));
                return self.fault(line, None, Cure::Again);
            }
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                self.building = None;
                self.pending = false;
                crate::out::err_line("cockpit-tui: the request's envelope was not built");
                let line = "the request could not be built".to_string();
                return self.fault(line, None, Cure::Again);
            }
        };
        self.pending = false;
        if let Some(((system, prompt, model), note, _)) = self.request_with(built) {
            if let Some(n) = note {
                self.say_too(Level::Warn, n);
            }
            let p = self.run.as_ref().map_or(Profile::TEXT, |r| self.profile_for(&r.flow));
            self.timeout = p.timeout.unwrap_or(call.timeout);
            self.req = Some(Request::spawn_with(call, &p, &system, &prompt, &model));
            self.started = Some(Instant::now());
        }
    }

    /// The viewer's `c` (#365): a Q&A about `a`, opened on the question's box.
    /// Nothing is sent until the question is.
    pub fn ask_open(&mut self, a: super::ask::AskCode) {
        let back = View::Compose;
        self.start(self.new_run(Flow::Ask(a), vec![], vec![], 0), back.clone());
        self.pending = false;
        self.building = None;
        self.busy_back = None;
        self.open_box(InputKind::FollowUp, back);
        self.lit = self.first_lit();
    }

    /// Takes a finished call's answer, if one has arrived.
    pub fn poll(&mut self) -> bool {
        // the project's own come first once git told the project
        if self.view == View::Saved
            && self.saved.as_ref().is_some_and(|l| l.waits)
            && (self.git_ended() || self.cap.repo.common().is_some())
        {
            self.open_saved(None);
        }
        if self.found.as_ref().is_some_and(|l| l.waits) && self.git_ended() {
            self.look_in_earlier();
        }
        if !matches!(self.view, View::Doing | View::Waiting { .. }) {
            (self.agents, self.waiting) = (None, None);
        }
        if self.agents.as_mut().is_some_and(Agents::poll) {
            self.hears();
        }
        // Explain's list, collected on its own thread (#1000): taken before the frame draws
        if let Some(l) = self.changes.as_mut() {
            l.poll();
        }
        let Some(a) = self.req.as_mut().and_then(Request::poll) else {
            return false;
        };
        // read before reply(), which drops the Request; Some only for a stream call.
        // A failed call that read nothing has nothing to add to its error
        let read = self.req.as_ref().and_then(Request::events).map(Events::files_read);
        let read = read.filter(|r| a.is_ok() || !r.is_empty());
        self.reply(a);
        self.note_reads(read);
        true
    }

    /// The folder a reading call's paths are shown under, with its closing slash: the pane's
    /// folder (an exploring write or Explain) or the repo (an ask).
    fn reads_root(&self) -> String {
        let root = match self.run.as_ref().map(|r| &r.flow) {
            Some(Flow::Ask(a)) => a.repo.display().to_string(),
            _ => match self.explore_dir() {
                Ok(d) => d.display().to_string(),
                Err(_) => self.cap.path.clone(),
            },
        };
        format!("{}/", root.trim_end_matches('/'))
    }

    /// What a reading call does now, for Busy (#1881): its running tool call with each path
    /// under [`App::reads_root`] and that folder itself left out, such as `Read src/a.rs`, else
    /// that it thinks or writes. `None` for a text call. The model names the tool and its
    /// arguments: a bidi or control character in one is not drawn.
    pub fn busy_now(&self) -> Option<String> {
        let words = match self.req.as_ref()?.now()? {
            Now::Tool(words) => words,
            Now::Answer => return Some("thinking, or writing the answer".into()),
        };
        let root = self.reads_root();
        let shown = words.iter().filter(|w| **w != root.trim_end_matches('/'));
        let shown: Vec<&str> = shown.map(|w| w.strip_prefix(&root).unwrap_or(w)).collect();
        Some(crate::pick::clean(&shown.join(" ")))
    }

    /// The files a reading call read, relative to the pane's folder (an exploring
    /// write or Explain) or the repo (an ask): under an answer, else as a note on the view that opened, after
    /// a warning there, never in its place.
    fn note_reads(&mut self, read: Option<Vec<String>>) {
        let Some(read) = read else { return };
        let root = self.reads_root();
        // the model names the files: a bidi or control character in one is not drawn
        let names: Vec<String> = read
            .iter()
            .map(|p| crate::pick::clean(p.strip_prefix(&root).unwrap_or(p)))
            .collect();
        let text = match names.len() {
            0 => "read no files".to_string(),
            1 => format!("read 1 file: {}", names[0]),
            n if n <= 3 => format!("read {n} files: {}", names.join(", ")),
            n => format!("read {n} files: {} and {} more", names[..3].join(", "), n - 3),
        };
        match self.run.as_mut() {
            Some(r) if matches!(self.view, View::Answer { .. }) => r.read = Some(text),
            _ => self.say_too(Level::Info, text),
        }
    }

    /// `text` after the note on screen, never in its place. A warning or an error stays one.
    pub(super) fn say_too(&mut self, level: Level, text: String) {
        match self.note.take() {
            Some(n) => self.say(if n.level == Level::Info { level } else { n.level }, format!("{}; {text}", n.text)),
            None => self.say(level, text),
        }
    }

    /// Takes `part` out of the note on screen, which [`Self::say_too`] may have joined to another.
    pub(super) fn unsay(&mut self, part: &str) {
        let Some(n) = self.note.as_mut().filter(|n| n.text.contains(part)) else {
            return;
        };
        let rest: Vec<&str> = n
            .text
            .split(part)
            .map(|p| p.trim_matches([';', ' ']))
            .filter(|p| !p.is_empty())
            .collect();
        match rest.is_empty() {
            true => self.note = None,
            false => n.text = rest.join("; "),
        }
    }

    /// What cockpit-panel did with kept work that no panel can open, `gone` being
    /// `COCKPIT_PANEL_DROPPED`: `%N=<buffer>` for a text now in that tmux buffer (#3082). The note on
    /// screen goes after it.
    pub fn gone_panes(&mut self, gone: &str) {
        let words = gone.split(' ').filter_map(|w| w.split_once('='));
        let names: Vec<&str> = words.filter(|(p, _)| crate::board::is_pane_id(p)).map(|(_, b)| b).collect();
        let s = match names.len() {
            0 => return,
            1 => "",
            _ => "s",
        };
        let said = format!("in tmux buffer{s} {}: the work an earlier panel kept", names.join(" "));
        match self.note.take() {
            Some(n) => self.say(n.level, format!("{said}; {}", n.text)),
            None => self.say(Level::Info, said),
        }
    }

    /// Holds what the run wrote for [`App::keep_written`].
    fn remember(&mut self, wrote: &Wrote) {
        self.kept = false;
        if let (Some(_), Some(r)) = (&self.history, &self.run) {
            self.written = history::entry(r, wrote, self.work_dir(), self.cap.repo.common(), &self.cap.name);
        }
    }

    /// Writes what the run wrote into the history (#2920). The event loop calls it once the frame
    /// with the text is drawn and before it reads a key, so a slow disk never holds the text back
    /// and a quick `^C` never loses the entry. True when it failed: the note that says so needs a
    /// frame.
    pub fn keep_written(&mut self) -> bool {
        let (Some(dir), Some(e)) = (&self.history, self.written.take()) else {
            return false;
        };
        let kept = match dir {
            Ok(d) => history::keep(d, e, self.cap.history_keep.as_deref()),
            Err(why) => Err(format!("not kept in the earlier prompts: {why}")),
        };
        self.kept = kept.is_ok();
        let why = match kept {
            Ok(None) => return false,
            Ok(Some(why)) => why,
            Err(why) => {
                // the next use of the same answers tries again
                if let Some(f) = &mut self.fill {
                    f.kept = None;
                }
                why
            }
        };
        self.say_too(Level::Error, why);
        true
    }

    fn cancel(&mut self) {
        if let Some(mut r) = self.req.take() {
            r.cancel();
        }
        // an envelope still on its thread is dropped with its receiver
        self.building = None;
        self.pending = false;
        self.no_answer();
        self.say_too(Level::Info, "cancelled".into());
        self.reuse_over();
    }

    /// The failed or cancelled call is dropped: back to the view it went out from.
    fn no_answer(&mut self) {
        (self.run, self.before) = self.without_call();
        self.view = self.busy_back.take().unwrap_or(View::Compose);
    }

    /// The run and what it goes back to, without the turn of a call that is out or failed. The first
    /// call of a round takes the round with it.
    pub fn without_call(&self) -> (Option<Run>, Option<Before>) {
        let out = matches!(under(&self.view), View::Busy | View::Error { .. });
        if let Some(b) = self.before.as_ref().filter(|b| out && self.busy_back.as_ref() == Some(&b.view)) {
            return (Some(b.run.clone()), None);
        }
        let mut run = self.run.clone();
        if let Some(r) = run.as_mut() {
            drop_pending_in(r, self.busy_back.as_ref());
        }
        (run, self.before.clone())
    }

    fn retry(&mut self) {
        let back = self.busy_back.clone().unwrap_or(View::Compose);
        self.busy(back);
    }

    /// Logs why a call failed, and gives it as a line to show.
    fn failed(&self, f: &Fail) -> String {
        if let Fail::Setting(why) | Fail::Unread(why) = f {
            return why.clone();
        }
        crate::out::err_line(format_args!("cockpit-tui: claude failed: {f}"));
        if matches!(f, Fail::Timeout) && !self.timeout.is_zero() {
            return format!("Claude took longer than {} s", self.timeout.as_secs());
        }
        let t = f.to_string();
        let cut = if t.chars().count() > 160 { "..." } else { "" };
        format!("Claude failed: {}{cut}", t.chars().take(160).collect::<String>())
    }

    /// The answer from claude, or why there is none.
    pub fn reply(&mut self, a: Result<String, Fail>) {
        self.req = None;
        self.started = None;
        if self.asks_reuse() {
            return self.reuse_reply(a);
        }
        self.replied(a);
        self.lit = self.first_lit();
    }

    /// The call got no answer, and `cure` says which button is lit.
    fn fault(&mut self, line: String, hint: Option<String>, cure: Cure) {
        self.view = View::Error { line, hint, cure };
        self.lit = self.first_lit();
    }

    fn replied(&mut self, a: Result<String, Fail>) {
        let out = match a {
            Ok(o) => o,
            Err(f) => {
                let cure = match f {
                    Fail::Setting(_) | Fail::Unread(_) => Cure::Elsewhere,
                    Fail::Budget { .. } => Cure::Words,
                    _ => Cure::Again,
                };
                return self.fault(self.failed(&f), self.fail_hint(&f), cure);
            }
        };
        let Some(r) = self.run.as_mut() else { return };
        // what the call carried, for a write that asks with no questions left
        let carried = Carried {
            pending: std::mem::take(&mut r.pending_turn),
            from: r.guessed_from.take(),
        };
        let (rounds, max) = (r.rounds, r.max);
        // a text or an answer that a question of this reply leads back to
        let led = self.before.is_some() || r.answered();
        let mut cut = None;
        let reply = match &r.flow {
            Flow::Write { out: want, .. } => {
                let p = parse::write(&out, *want);
                cut = p.cut_off;
                p.reply
            }
            Flow::Fix { .. } => parse::fix(&out),
            Flow::Explain => parse::explain(&out),
            Flow::Ask(_) => parse::explain(&out),
        };
        let explain = r.flow.is_qa();
        if let Some(t) = cut {
            self.say_too(
                Level::Warn,
                format!("the reply looks cut off (no </{t}>): check it, or write it again under More"),
            );
        }
        // with no questions left a batch is its first question, the one that matters most
        let reply = match reply {
            Reply::Batch(qs) if rounds >= max => match qs.into_iter().next() {
                Some(Query { text, options }) => Reply::Question { text, options },
                None => Reply::Untagged(out.trim().into()),
            },
            r => r,
        };
        // a guess answered the batch's later questions: once a reply other than a
        // question lands, none are left to ask, and a hide must not keep them
        if !matches!(reply, Reply::Question { .. } | Reply::Batch(_) | Reply::Unsupported(_))
            && let Some(r) = self.run.as_mut()
        {
            r.ahead.clear();
        }
        match reply {
            Reply::Question { text, options } if rounds < max => self.ask(vec![Query { text, options }]),
            Reply::Batch(qs) => self.ask(qs),
            Reply::Question { text, .. } if explain => self.answer(out.trim().into(), format!("(Claude still asks: {text})"), None),
            // a question is not text to paste: no Result, so no insert or send
            Reply::Question { text, .. } => self.write_now(text, carried),
            Reply::Answer { text, ready } => self.answer(out.trim().into(), text, ready),
            Reply::Prompt(t) => self.result(saved::PROMPT, t),
            Reply::Text(t) if matches!(self.run.as_ref().map(|r| &r.flow), Some(Flow::Fix { .. })) => {
                self.result("Your text, spelling fixed", t)
            }
            Reply::Text(t) => self.result("Your message", t),
            Reply::Hint(t) => self.result("Your short answer", t),
            Reply::Format { lang, body } => {
                let lang = if lang.is_empty() { "text".into() } else { lang };
                self.result(&format!("Your file ({lang})"), body)
            }
            Reply::Steps { steps, command } => {
                let lang = steps
                    .iter()
                    .find(|s| !s.cmd.is_empty())
                    .map_or("bash", |s| s.lang.as_str())
                    .to_string();
                let label = if command || steps.len() == 1 {
                    format!("Your shell command ({lang})")
                } else {
                    format!("Your commands in steps ({lang})")
                };
                self.view = View::Steps {
                    label,
                    done: vec![false; steps.len()],
                    items: steps,
                    sel: 0,
                };
            }
            Reply::Untagged(t) => self.result("Your text", t),
            Reply::Unsupported(tag) => {
                crate::out::err_line(format_args!("cockpit-tui: claude answered with <{tag}>"));
                // no answer: the line is back in its box, so leaving drops its turn
                if let Some(r) = self.run.as_mut() {
                    (r.pending_turn, r.guessed_from) = (carried.pending, carried.from);
                }
                let hint = "Ask for a prompt or a command instead.";
                self.fault("the panel can't take file edits".into(), Some(hint.into()), Cure::Words);
            }
        }
        let answered = matches!(self.view, View::Result { .. } | View::Steps { .. } | View::Answer { .. });
        // the questions of this run went on or are answered
        if (answered || matches!(self.view, View::Question { .. })) && !led && self.run.as_ref().is_some_and(|r| !r.qstack.is_empty()) {
            if let Some(p) = self.asked.as_mut().filter(|_| answered) {
                // what is left in its boxes goes with the answers typed before, each under its question
                p.asides.extend(self.asides.extract_if(.., |a| a.kind == InputKind::Other));
            }
            self.leave_open(None);
        }
        if answered {
            self.asked_all();
        }
        if matches!(self.view, View::Result { .. } | View::Steps { .. })
            && matches!(self.run.as_ref().map(|r| &r.flow), Some(Flow::Write { .. } | Flow::Fix { .. }))
        {
            self.before = None;
            if matches!(self.run.as_ref().map(|r| &r.flow), Some(Flow::Write { .. })) {
                self.out = usual(&self.cap);
            }
            match self.view.clone() {
                View::Result { label, text, .. } => self.remember(&Wrote::Text(&label, &text)),
                View::Steps { label, items, .. } => self.remember(&Wrote::Steps(&label, &items)),
                _ => {}
            }
        }
    }

    /// A write that asks with no questions left is told once to write it, with
    /// Claude Code's options or a placeholder for what only the user knows. Asked
    /// again, or a fix, the error; esc then drops what the call carried.
    fn write_now(&mut self, text: String, Carried { pending, from }: Carried) {
        let Some(r) = self.run.as_mut() else { return };
        (r.pending_turn, r.guessed_from) = (pending, from);
        let write = matches!(r.flow, Flow::Write { .. });
        let last = r.turns.last_mut().filter(|t| t.role == Role::User && pending);
        if !write || last.as_ref().is_some_and(|t| t.text.ends_with(WRITE_NOW)) {
            let line = format!("Claude has no questions left and still asks: {text}");
            // it fits the button that leads back
            let hint = match self.busy_back {
                Some(View::Question { .. }) => "Pick \"Something else\" on the question to answer in your own words.",
                Some(View::Input { .. }) => "Say it in other words.",
                _ => "Put the answer in your words.",
            };
            return self.fault(line, Some(hint.into()), Cure::Words);
        }
        crate::out::err_line("cockpit-tui: a write asked with no questions left, retrying once");
        // into the turn in flight, so a cancel drops the answer with it
        match last {
            Some(t) => t.text = format!("{}\n\n{WRITE_NOW}", t.text),
            None => r.turns.push(Turn {
                role: Role::User,
                text: WRITE_NOW.into(),
            }),
        }
        r.pending_turn = true;
        self.retry();
    }

    fn result(&mut self, label: &str, text: String) {
        self.view = View::Result {
            label: label.into(),
            text,
            scroll: 0,
        };
    }

    fn answer(&mut self, raw: String, text: String, ready: Option<String>) {
        let of = self.of();
        if let Some(r) = self.run.as_mut() {
            // a question that Esc left open has the pane it was asked for, and so has its answer
            let open = !r.answered() && r.of.is_some();
            r.turns.push(Turn {
                role: Role::Assistant,
                text: raw,
            });
            let shown = if text.is_empty() { "(see the prompt below)".into() } else { text };
            r.log.push((false, shown));
            r.read = None;
            // an answer with no prompt leaves an older one on the button, for the pane that one was for
            if !open && (ready.is_some() || r.ready.is_none()) {
                r.of = Some(of);
            }
        }
        // a prompt a later answer offers again as it was is kept once
        let offered = ready.filter(|t| self.run.as_ref().is_some_and(|r| r.ready.as_ref() != Some(t)));
        if let Some(t) = offered {
            self.remember(&Wrote::Text(saved::PROMPT, &t));
            if let Some(r) = self.run.as_mut() {
                r.ready = Some(t);
            }
        }
        // an Explain's first answer opens at its top, a later one at its end
        let explain = self.run.as_ref().filter(|r| r.flow == Flow::Explain);
        let top = explain.is_some_and(|r| r.log.iter().filter(|l| !l.0).count() == 1);
        self.view = View::Answer {
            scroll: if top { 0 } else { usize::MAX },
        };
    }

    /// A reply's questions, never more than the questions left: past those, its
    /// first, which the prompt orders most important first. Each counts as asked.
    fn ask(&mut self, mut qs: Vec<Query>) {
        let Some(r) = self.run.as_mut() else { return };
        qs.truncate(r.max.saturating_sub(r.rounds).max(1));
        r.rounds += qs.len();
        let first = qs.remove(0);
        r.ahead = qs;
        self.show(first, 0);
        let Some(r) = &self.run else { return };
        let there = r.ahead.iter().map(|a| &a.text).chain(r.qstack.iter().map(|s| &s.text));
        let there: Vec<_> = there.cloned().collect();
        self.let_go(|kind, about| kind == InputKind::Other && !there.contains(about));
    }

    /// Puts `q` on screen as question `at` of its batch, with its turn.
    fn show(&mut self, q: Query, at: usize) {
        let Some(r) = self.run.as_mut() else { return };
        r.turns.push(Turn {
            role: Role::Assistant,
            text: asked(&q),
        });
        let Query { text, options } = q;
        r.qstack.push(Shown {
            text: text.clone(),
            options: options.clone(),
            turns: r.turns.clone(),
            at,
        });
        r.question = text;
        r.options = options;
        self.view = View::Question { sel: 0, scroll: None };
    }

    /// An answer given in the view `from`: the batch's next question, or after its last, every
    /// answer in one call.
    fn pick(&mut self, answer: String, from: View) {
        let Some(r) = self.run.as_mut() else { return };
        if r.ahead.is_empty() {
            return self.send(answer, from);
        }
        if r.flow.is_qa() {
            r.log.push((true, answer.clone()));
        }
        r.turns.push(Turn {
            role: Role::User,
            text: answer,
        });
        let (at, next) = (r.place().0, r.ahead.remove(0));
        self.show(next, at);
    }

    fn send(&mut self, answer: String, from: View) {
        let Some(r) = self.run.as_mut() else { return };
        r.answer(answer);
        self.busy(from);
    }

    /// Where [`App::leave`] goes, named for the `?` overlay.
    pub fn leave_to(&self) -> &'static str {
        match &self.before {
            Some(b) if matches!(b.view, View::Input { .. }) => return "change",
            Some(_) => return "text",
            None => {}
        }
        match self.run.as_ref().map(|r| &r.flow) {
            Some(f) if f.is_qa() && self.explain_answered() => "answer",
            None if self.entry.is_some() && self.found.is_some() => "box",
            None if self.fixed().is_some() || self.entry.is_some() => "saved prompts",
            _ => "box",
        }
    }

    /// Out of the question rounds, to where the flow or its last round began.
    fn leave(&mut self) {
        self.asked_all();
        if let Some(Before { view, run }) = self.before.take() {
            return (self.view, self.run) = (view, Some(run));
        }
        match self.leave_to() {
            "answer" => {
                if let Some(r) = self.run.as_mut() {
                    r.qstack.clear();
                    r.ahead.clear();
                }
                self.view = View::Answer { scroll: usize::MAX };
            }
            "saved prompts" => self.leave_fill(),
            _ if self.run.is_none() && self.entry.is_some() && self.found.is_some() => self.leave_found(),
            _ => {
                self.end_run();
                self.view = View::Compose;
            }
        }
    }

    fn question_key(&mut self, k: KeyEvent, sel: usize, scroll: Option<usize>) {
        let n = self.run.as_ref().map_or(0, |r| r.options.len());
        let page = self.room.saturating_sub(1).max(1);
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.view = View::Question {
                    sel: sel.saturating_sub(1),
                    scroll: None,
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.view = View::Question {
                    sel: (sel + 1).min(n + 1),
                    scroll: None,
                }
            }
            // from the selection, PgUp goes to the question's start: it is what was cut
            KeyCode::PageUp => {
                let scroll = Some(scroll.map_or(0, |s| s.saturating_sub(page)));
                self.view = View::Question { sel, scroll }
            }
            // at the bottom it follows the selection again
            KeyCode::PageDown => {
                let scroll = scroll.map(|s| s + page).filter(|&s| s < self.bottom);
                self.view = View::Question { sel, scroll }
            }
            KeyCode::Char(c @ '1'..='9') => {
                let i = c as usize - '1' as usize;
                if self.rows().is_some_and(|(_, all)| self.lights(i, sel, &all, None)) {
                    self.view = View::Question { sel: i, scroll: None };
                } else {
                    self.answer_row(i);
                }
            }
            KeyCode::Enter => self.answer_row(sel),
            KeyCode::Esc => self.back(),
            _ => {}
        }
    }

    /// Row `i` of the question on screen: an option, the person's own answer, or a guess.
    fn answer_row(&mut self, i: usize) {
        let n = self.run.as_ref().map_or(0, |r| r.options.len());
        match i {
            _ if i < n => self.pick_option(i),
            _ if i == n => self.open_box(InputKind::Other, View::Question { sel: i, scroll: None }),
            _ if i == n + 1 => {
                if let Some(r) = self.run.as_mut() {
                    r.guess();
                }
                self.busy(View::Question { sel: 0, scroll: None });
            }
            _ => {}
        }
    }

    /// Whether row `i` of the question on screen starts a call.
    fn answer_pays(&self, i: usize) -> bool {
        let of = |r: &Run| i > r.options.len() || i < r.options.len() && r.ahead.is_empty();
        self.run.as_ref().is_some_and(of)
    }

    /// The line of row `i` of the question on screen, and the whole sentence of a paid one.
    fn answer_line(&self, i: usize) -> (String, String) {
        let Some(r) = &self.run else { return Default::default() };
        if i == r.options.len() {
            return (FREE.into(), String::new());
        }
        if i > r.options.len() {
            let (line, says) = self.costs(Run::guess);
            return (line, format!("Claude decides {}. {says}", r.left()));
        }
        self.answer_costs()
    }

    /// What an answer to the question on screen does and costs.
    fn answer_costs(&self) -> (String, String) {
        match self.run.as_ref().map_or(0, |r| r.ahead.len()) {
            0 => self.costs(|r| r.answer(String::new())),
            n => (format!("Nothing is sent yet. {n} more to go."), String::new()),
        }
    }

    /// Whether Esc on a question goes to one before it.
    pub fn asked_before(&self) -> bool {
        let old = self.before.as_ref().map_or(0, |b| b.run.qstack.len());
        self.run.as_ref().is_some_and(|r| r.qstack.len() > old + 1)
    }

    fn pick_option(&mut self, i: usize) {
        if let Some(label) = self.run.as_ref().and_then(|r| r.options.get(i)).map(|o| o.label.clone()) {
            self.pick(label, View::Question { sel: 0, scroll: None });
        }
    }

    /// The previous question, its answer dropped, or out of the flow. Within a
    /// batch the one left is asked again after it; past the batch's first, the
    /// batch goes and the round before it is back on its last question.
    fn back(&mut self) {
        // a question with a text or an answer before it leads back there
        let open = self.run.clone().filter(|r| self.before.is_none() && !r.answered());
        let first = open.is_some();
        // an Esc more in the same questions keeps the one that the first Esc was on
        let further = |r: &Run| self.asked.as_ref().is_some_and(|p| p.run.qstack.starts_with(&r.qstack));
        if let Some(mut run) = open.filter(|r| !further(r)) {
            run.of.get_or_insert_with(|| self.of());
            self.leave_open(Some(Past { run, asides: vec![] }));
        }
        let Some(r) = self.run.as_mut() else { return self.leave() };
        match r.qstack.pop() {
            Some(s) if s.at > 0 => r.ahead.insert(
                0,
                Query {
                    text: s.text,
                    options: s.options,
                },
            ),
            _ => r.ahead.clear(),
        }
        // the questions of the rounds before this one are answered in the text it began on
        let old = self.before.as_ref().map_or(0, |b| b.run.qstack.len());
        match r.qstack.get(old..).and_then(<[Shown]>::last).cloned() {
            Some(s) => {
                r.question = s.text;
                r.options = s.options;
                r.turns = s.turns;
                r.rounds = r.qstack.len() + r.ahead.len();
                self.view = View::Question { sel: 0, scroll: None };
            }
            None => {
                if let Some(p) = self.asked.as_mut().filter(|_| first) {
                    p.asides.extend(self.asides.extract_if(.., |a| a.kind != InputKind::Explain));
                }
                self.leave()
            }
        }
    }

    /// Esc leaves the question of `asked` open, or none is open any more. What was typed for the one before
    /// leaves the panel, but for what the run on screen has too.
    fn leave_open(&mut self, asked: Option<Past>) {
        let Some(old) = std::mem::replace(&mut self.asked, asked) else {
            return;
        };
        let here = self.run.as_ref().map_or(vec![], Run::typed);
        let mut out = old.run.typed();
        out.retain(|t| !here.contains(t));
        out.extend(old.asides.into_iter().map(|a| (a.about, a.text)));
        let one = out.len() == 1;
        let named = |(q, t): (String, String)| if one { t } else { format!("{q}\n{t}") };
        self.let_out(out.into_iter().map(named).collect());
    }

    /// The question that the words of a box answer. The others belong to the whole conversation.
    fn about(&self, kind: InputKind) -> String {
        match kind {
            InputKind::Other => self.run.as_ref().map_or_else(String::new, |r| r.question.clone()),
            _ => String::new(),
        }
    }

    /// Opens a one-line box over `back`, with the words that were left in it.
    fn open_box(&mut self, kind: InputKind, back: View) {
        let about = self.about(kind);
        let left = self.asides.iter().position(|a| a.kind == kind && a.about == about);
        let text = left.map(|i| self.asides.remove(i).text).unwrap_or_default();
        self.view = View::Input {
            kind,
            cur: text.len(),
            text,
            back: Box::new(back),
        };
    }

    /// The run is over. One with an answer stays as the last answer, with the words left in its boxes, in
    /// the place of an older one.
    fn end_run(&mut self) {
        let old = Past::renew(&mut self.past, self.run.take(), &mut self.asides);
        self.drop_asides();
        self.let_out(old.into_iter().map(|a| a.text).collect());
    }

    /// The conversation of `p`, a question left open or the last answer, is on screen again.
    fn reopen(&mut self, p: Option<Past>, view: View) {
        let Some(Past { run, asides }) = p else { return };
        self.end_run();
        (self.run, self.last_step) = (Some(run), None);
        self.asides.extend(asides);
        self.view = view;
    }

    /// The conversation is gone, and with it what its boxes were about.
    fn drop_asides(&mut self) {
        self.let_go(|kind, _| kind != InputKind::Explain);
    }

    /// No question is open, and none leads back to one.
    fn asked_all(&mut self) {
        self.let_go(|kind, _| kind == InputKind::Other);
    }

    /// The words that no box leads to any more leave the panel, and none is dropped without a word (#3010).
    fn let_go(&mut self, gone: impl Fn(InputKind, &String) -> bool) {
        let out = self.asides.extract_if(.., |a| gone(a.kind, &a.about)).map(|a| a.text).collect();
        self.let_out(out);
        self.cleared
            .retain(|own, _| own.as_ref().is_none_or(|(kind, about)| !gone(*kind, about)));
    }

    fn let_out(&mut self, out: Vec<String>) {
        self.loads |= !out.is_empty();
        self.gone.extend(out);
    }

    /// The words of [`App::gone`] as one text, when they are to be put in a tmux buffer now.
    pub fn puts_by(&mut self) -> Option<String> {
        std::mem::take(&mut self.loads).then(|| sanitize(&self.gone.join("\n\n")))
    }

    /// Says where they are: in the tmux buffer, or still in the panel, which keeps them when it closes.
    pub fn put_by(&mut self, buffer: Result<String, String>) {
        match buffer {
            Ok(b) => {
                self.gone.clear();
                self.say_too(Level::Info, format!("in tmux buffer {b}: words you left unfinished"));
            }
            Err(why) => self.say_too(
                Level::Error,
                format!("words you left unfinished are in no tmux buffer yet, the next panel here tries again: {why}"),
            ),
        }
    }

    fn input_key(&mut self, k: KeyEvent, ctrl: bool, kind: InputKind, mut text: String, mut cur: usize, back: View) {
        match k.code {
            KeyCode::Esc => {
                self.note = None;
                let typed = !text.trim().is_empty();
                if typed && back == View::Compose {
                    // the first question about code: nothing leads back to its box
                    (self.cur, self.draft) = (text.len(), text);
                } else if typed {
                    let about = self.about(kind);
                    self.asides.push(Aside { kind, about, text });
                }
                return self.view = back;
            }
            KeyCode::Enter if text.trim().is_empty() => self.say(Level::Warn, "type something first"),
            KeyCode::Enter => {
                let t = text.trim().to_string();
                // an answer or a follow-up with no conversation to join: the box stays
                let joins = kind == InputKind::Explain || self.run.is_some();
                if joins {
                    // the call goes out from the box, so a call with no answer comes back to the
                    // line it was sent from (#3010)
                    let from = View::Input {
                        kind,
                        text: t.clone(),
                        cur: t.len(),
                        back: Box::new(back),
                    };
                    return match kind {
                        InputKind::Other => self.pick(t, from),
                        InputKind::Explain => self.explain(&t, &t, from),
                        InputKind::Change => self.change(t, from),
                        InputKind::FollowUp => {
                            if let Some(r) = self.run.as_mut() {
                                r.follow(t);
                            }
                            self.busy(from);
                        }
                    };
                }
            }
            _ => self.cap_note(edit(&mut text, &mut cur, k, ctrl, false)),
        }
        self.view = View::Input {
            kind,
            text,
            cur,
            back: Box::new(back),
        };
    }

    fn result_key(&mut self, k: KeyEvent, text: String, scroll: usize, label: String) {
        if let Some(scroll) = self.scrolled(k.code, scroll) {
            return self.view = View::Result { label, text, scroll };
        }
        match k.code {
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right | KeyCode::Enter => {
                self.row_key(k.code, View::Result { label, text, scroll })
            }
            KeyCode::Esc => self.leave(),
            _ => self.view = View::Result { label, text, scroll },
        }
    }

    /// One more round of the write with what should change as a turn, `from` its box over the text.
    fn change(&mut self, what: String, from: View) {
        let was = written(under_box(&from));
        self.round(from.clone());
        let Some(r) = self.run.as_mut() else {
            return self.view = from;
        };
        r.change(&what, &was);
        self.busy(from);
    }

    fn steps_key(&mut self, k: KeyEvent, label: String, items: Vec<Step>, mut sel: usize, done: Vec<bool>) {
        let last = items.len().saturating_sub(1);
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => sel = sel.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => sel = (sel + 1).min(last),
            KeyCode::Char(c @ '1'..='9') if (c as usize - '1' as usize) < items.len() => sel = c as usize - '1' as usize,
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right | KeyCode::Enter => {
                return self.row_key(k.code, View::Steps { label, items, sel, done });
            }
            KeyCode::Esc => return self.leave(),
            _ => {}
        }
        self.view = View::Steps { label, items, sel, done };
    }

    fn explain_ask_key(&mut self, k: KeyEvent, sel: usize) {
        let pick = match k.code {
            KeyCode::Esc => return self.view = View::Compose,
            KeyCode::Up | KeyCode::Char('k') => {
                return self.view = View::ExplainAsk {
                    sel: sel.saturating_sub(1),
                };
            }
            KeyCode::Down | KeyCode::Char('j') => {
                return self.view = View::ExplainAsk {
                    sel: (sel + 1).min(QUICK.len()),
                };
            }
            KeyCode::Enter => sel,
            KeyCode::Char(c @ '1'..='5') => {
                let i = c as usize - '1' as usize;
                if self.rows().is_some_and(|(_, all)| self.lights(i, sel, &all, None)) {
                    return self.view = View::ExplainAsk { sel: i };
                }
                i
            }
            _ => return,
        };
        self.act_on(Do::Quick(pick), View::ExplainAsk { sel });
    }

    fn answer_key(&mut self, k: KeyEvent, scroll: usize) {
        if let Some(scroll) = self.scrolled(k.code, scroll) {
            return self.view = View::Answer { scroll };
        }
        match k.code {
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right | KeyCode::Enter => {
                self.row_key(k.code, View::Answer { scroll });
            }
            KeyCode::Esc => {
                self.end_run();
                self.view = View::Compose;
            }
            _ => {}
        }
    }
}

/// The row a list goes to on Tab and the arrows, round at its ends.
fn listed(code: KeyCode, sel: usize, n: usize) -> usize {
    match code {
        KeyCode::Up | KeyCode::BackTab => (sel + n - 1) % n,
        KeyCode::Down | KeyCode::Tab => (sel + 1) % n,
        _ => sel,
    }
}

/// The text that `view` holds for its buttons: the result, or the selected step's command, else its note.
fn acted(view: &View) -> String {
    match view {
        View::Ask {
            what: Asked::Goes(text) | Asked::Lines { text, .. },
            ..
        } => text.clone(),
        View::Result { text, .. } => text.clone(),
        View::Steps { items, sel, .. } => items
            .get(*sel)
            .map(|s| if s.cmd.is_empty() { &s.note } else { &s.cmd })
            .cloned()
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// The view that the questions over it were asked from.
fn unasked(v: View) -> View {
    match v {
        View::Ask { back, .. } => unasked(*back),
        v => v,
    }
}

fn lines_of(text: &str) -> usize {
    text.trim_end_matches('\n').split('\n').count()
}

/// The words that ask Claude to change `was`, its own text.
pub fn change_turn(what: &str, was: &str) -> String {
    format!("{CHANGE}{what}\nWrite it again with that change and keep the rest. It was:\n{was}")
}

/// All of the text on `view`, a result or steps, as a change of it sends and shows it.
pub fn written(view: &View) -> String {
    match view {
        View::Steps { items, .. } => {
            let one = |s: &Step| [s.note.as_str(), s.cmd.as_str()].join("\n").trim().to_string();
            items.iter().map(one).collect::<Vec<_>>().join("\n\n")
        }
        v => acted(v),
    }
}

/// The `Assumed: <what> (<why>)` lines the result ends with, trimmed, in order.
/// Only the closing run: one inside the prompt, a quoted log say, is the prompt's.
pub fn assumed(text: &str) -> Vec<&str> {
    let mut all: Vec<&str> = text
        .lines()
        .map(str::trim)
        .rev()
        .skip_while(|l| l.is_empty())
        .take_while(|l| l.starts_with("Assumed:"))
        .collect();
    all.reverse();
    all
}

/// The shared text-box keys, at the cursor `cur`. `multi` makes Enter a
/// newline. Returns how many characters the MAX_DRAFT cap turned away.
pub(crate) fn edit(text: &mut String, cur: &mut usize, k: KeyEvent, ctrl: bool, multi: bool) -> usize {
    let c = boundary(text, *cur);
    let home = text[..c].rfind('\n').map_or(0, |i| i + 1);
    let end = text[c..].find('\n').map_or(text.len(), |i| c + i);
    let at = |i: usize| (i, i);
    // the cursor goes to `from`, and `from..to` is deleted
    let (from, to) = match k.code {
        KeyCode::Left if ctrl => at(word_left(text, c)),
        KeyCode::Right if ctrl => at(word_right(text, c)),
        KeyCode::Left => at(prev(text, c)),
        KeyCode::Right => at(next(text, c)),
        KeyCode::Home => at(home),
        KeyCode::Char('a') if ctrl => at(home),
        KeyCode::End => at(end),
        KeyCode::Char('e') if ctrl => at(end),
        KeyCode::Backspace => (prev(text, c), c),
        KeyCode::Delete => (c, next(text, c)),
        KeyCode::Char('w') if ctrl => (word_left(text, c), c),
        // the whole text, not only what is before the cursor as in readline (#3251)
        KeyCode::Char('u') if ctrl => (0, text.len()),
        KeyCode::Char('j') if ctrl && multi => return put(text, cur, "\n"),
        KeyCode::Enter if multi => return put(text, cur, "\n"),
        KeyCode::Char(ch) if !ctrl => {
            *cur = c;
            // as a paste, with no direction mark: no insert sends one, and nothing shows it
            return put(text, cur, &sanitize(ch.encode_utf8(&mut [0; 4])));
        }
        _ => at(c),
    };
    text.replace_range(from..to, "");
    *cur = from;
    0
}

/// `i` moved back onto a grapheme boundary, and into the text.
pub fn boundary(text: &str, i: usize) -> usize {
    let mut i = i.min(text.len());
    while !text.is_char_boundary(i) {
        i -= 1;
    }
    if GraphemeCursor::new(i, text.len(), true).is_boundary(text, 0) == Ok(true) {
        i
    } else {
        prev(text, i)
    }
}

/// Moves by grapheme cluster: a ZWJ family, a skin tone or a flag draws as
/// one symbol, and a cursor inside it would split it on Backspace.
fn prev(text: &str, i: usize) -> usize {
    let r = GraphemeCursor::new(i, text.len(), true).prev_boundary(text, 0);
    r.ok().flatten().unwrap_or(0)
}

fn next(text: &str, i: usize) -> usize {
    let r = GraphemeCursor::new(i, text.len(), true).next_boundary(text, 0);
    r.ok().flatten().unwrap_or(text.len())
}

/// A cluster is whitespace by its first char: a space with a mark on it too.
fn blank(g: &str) -> bool {
    g.starts_with(char::is_whitespace)
}

/// The start of the word before `i`, past the whitespace in between.
fn word_left(text: &str, i: usize) -> usize {
    let mut at = 0;
    for (j, g) in text[..i].grapheme_indices(true).rev().skip_while(|(_, g)| blank(g)) {
        if blank(g) {
            break;
        }
        at = j;
    }
    at
}

/// The end of the word after `i`, past the whitespace in between.
fn word_right(text: &str, i: usize) -> usize {
    let mut it = text[i..].grapheme_indices(true).skip_while(|(_, g)| blank(g));
    it.find(|(_, g)| blank(g)).map_or(text.len(), |(j, _)| i + j)
}

/// Inserts at the cursor the clusters that fit under MAX_DRAFT; the cursor goes
/// after them and past a mark they joined. Returns the count left out.
pub(crate) fn put(text: &mut String, cur: &mut usize, s: &str) -> usize {
    let mut room = MAX_DRAFT.saturating_sub(text.chars().count());
    let kept: String = s
        .graphemes(true)
        .take_while(|g| {
            let n = g.chars().count();
            let fits = n <= room;
            room = room.saturating_sub(n);
            fits
        })
        .collect();
    insert(text, cur, &kept);
    s.chars().count() - kept.chars().count()
}

/// Inserts `s` at the cursor, which goes after it.
fn insert(text: &mut String, cur: &mut usize, s: &str) {
    let c = boundary(text, *cur);
    text.insert_str(c, s);
    let after = c + s.len();
    // a letter typed before a stray combining mark takes the mark: step past it
    *cur = if GraphemeCursor::new(after, text.len(), true).is_boundary(text, 0) == Ok(true) {
        after
    } else {
        next(text, after)
    };
}

/// A bracketed paste, cleaned like the action file. Terminals send a pasted
/// newline as CR, so a lone `\r` is a line break too.
pub(crate) fn pasted(s: &str, multi: bool) -> String {
    let t = sanitize(&s.replace("\r\n", "\n").replace('\r', "\n"));
    if multi { t } else { t.split('\n').collect::<Vec<_>>().join(" ") }
}

/// A question as its assistant turn: the text, then the options it gave.
fn asked(q: &Query) -> String {
    let listed: Vec<&str> = q.options.iter().map(|o| o.label.as_str()).collect();
    if listed.is_empty() {
        q.text.clone()
    } else {
        format!("{} Options: {}", q.text, listed.join(" | "))
    }
}

pub fn bracketed_ok(cmd: &str) -> bool {
    claude_cmd(cmd) || BRACKETED_OK.contains(&cmd) || SSH_LIKE.contains(&cmd)
}

/// Whether a paste of `n` lines into `cmd` may run each line: the question's rule, and a
/// refused send's (#2875).
fn line_hazard(n: usize, cmd: &str) -> bool {
    n > 1 && !bracketed_ok(cmd)
}

/// What is said of the agent `name` whose row is still there.
fn gone(name: &str) -> String {
    format!("{name} is gone. Pick another one.")
}

/// What to do about a failure the panel knows; claude's own words stay on the line above. None at a limit:
/// what helps then depends on whose limit it is ([`App::fail_hint`]).
pub fn hint(f: &Fail) -> Option<&'static str> {
    let t = match f {
        Fail::Timeout | Fail::Budget { .. } => return None,
        Fail::Setting(_) => return Some("A changed setting counts when you open the panel again."),
        Fail::Unread(_) => return Some("Close the panel and open it again."),
        Fail::Failed(t) => t.to_ascii_lowercase(),
    };
    let has = |ws: &[&str]| ws.iter().any(|w| t.contains(w));
    if has(&["not logged in", "/login", "invalid api key", "authentication", "oauth"]) {
        Some("Run claude in a terminal and use /login, then try again.")
    } else if has(&["rate limit", "rate_limit", "usage limit", "429", "overloaded"]) {
        Some("A usage or rate limit. Wait a minute and try again.")
    } else if !t.starts_with("cannot write") && t.contains("(os error 2)") {
        Some("Claude is not installed here. Install Claude Code, or set COCKPIT_CLAUDE to its path.")
    } else {
        None
    }
}

/// The first of `refs` that `text` does not name ([`names`]), by its place,
/// 1-based; `None` when it names them all.
pub fn unnamed(text: &str, refs: &[RefItem]) -> Option<usize> {
    refs.iter().position(|r| !names(text, &r.text)).map(|i| i + 1)
}

/// `text` names `form` as given, as a whole token: before the match the
/// start, whitespace, a backtick or one of `(`, `[`, `'`, `"`; after it the
/// end, whitespace, a backtick, one of `)`, `]`, `'`, `"`, `,`, `;`, or one of
/// `.`, `:`, `!`, `?` that the end or whitespace follows (review-534's rule). So `@a.rs#L1` is not in `@a.rs#L1-2`, a whole `@b.md`
/// not in `@b.md#L5` or `@b.md.bak`, a bare `a.rs:1-2` not in `lib/a.rs:1-2`
/// or `@a.rs:1-2`; a sentence's full stop or comma after it still ends it.
pub fn names(text: &str, form: &str) -> bool {
    let opens = |c: char| c.is_whitespace() || matches!(c, '(' | '[' | '`' | '\'' | '"');
    let closes = |c: char| c.is_whitespace() || matches!(c, ')' | ']' | '`' | '\'' | '"' | ',' | ';');
    text.match_indices(form).any(|(i, _)| {
        let starts = text[..i].chars().next_back().is_none_or(opens);
        let mut after = text[i + form.len()..].chars();
        let ends = match after.next() {
            None => true,
            Some('.' | ':' | '!' | '?') => after.next().is_none_or(char::is_whitespace),
            Some(c) => closes(c),
        };
        starts && ends
    })
}

/// `text` cut to [`PREFILL_MAX`] characters, the `…` included, on whole
/// graphemes only (an e and its accent, a family emoji's seven chars, stay
/// together). It backs off to a space only within the last [`PREFILL_BACK`]
/// graphemes: a text with none near the cap (CJK) is cut there (review-510).
fn cut_prefill(text: &str) -> String {
    if text.chars().count() <= PREFILL_MAX {
        return text.to_string();
    }
    let (mut head, mut n): (Vec<&str>, usize) = (vec![], 0);
    for g in text.graphemes(true) {
        let c = g.chars().count();
        if n + c > PREFILL_MAX - 1 {
            break;
        }
        n += c;
        head.push(g);
    }
    let space = head
        .iter()
        .rev()
        .take(PREFILL_BACK)
        .position(|x| x.chars().all(char::is_whitespace));
    let keep = space.map_or(head.len(), |k| head.len() - 1 - k);
    format!("{}…", head[..keep].concat().trim_end())
}

/// How far back [`cut_prefill`] looks for a space.
const PREFILL_BACK: usize = 40;
