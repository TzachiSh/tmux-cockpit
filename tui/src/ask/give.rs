//! Giving the answer (#1507, #3467): what a person chose or typed for each question of a [`Popup`], or for a plan, in the
//! window and in the box beside the agent's screen alike, its send with [`answer::put`], and what became of it. Typed
//! words are in a file from the first letter on, so they outlive the board, and go to tmux's paste list when their question
//! went without them.
use super::answer::{self, Open, Refused, Reply};
use super::model::{Ask, Choice};
use super::popup::{Popup, Step, UNLIT};
use crate::board::both::{Both, LOCK_WAIT, Shared, lock, moved};
use crate::panel::app::{edit, pasted, put};
use crate::panel::view::vertical;
use crate::store::LocalStore;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long a hook and Claude Code have to take an answer. The hook looks twice a second.
const TAKEN: Duration = Duration::from_secs(10);

/// What an Enter does now ([`Popup::enters`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Enters {
    /// a new line in the own words
    Line,
    Nothing,
    /// back to the board
    Back,
    /// opens the agent's pane
    Opens,
    /// gives the answer
    Gives,
}

/// What Enter does with no words where nobody takes an answer.
const OPENS: &str = ". Enter opens it";

/// What a person gave so far, one for each question.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Given {
    use_id: String,
    /// the agent's name, for when its pane is closed
    who: String,
    /// the options picked where several may be
    pub(super) picked: Vec<Vec<usize>>,
    pub(super) own: Vec<String>,
    /// what Enter took
    pub(super) chosen: Vec<Option<Reply>>,
    /// the transcript, which says what the agent has
    at: Option<PathBuf>,
}

/// How the send went.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) enum Went {
    #[default]
    None,
    Sending(Instant),
    /// nothing was sent, or nobody took it, and why
    Not(String),
    /// another board, open as well, wrote what stands here
    Changed,
}

impl Given {
    pub(super) fn of(ask: &Ask, who: &str, at: Option<&Path>) -> Self {
        let n = ask.questions.len();
        Self {
            use_id: ask.use_id.clone(),
            who: who.into(),
            picked: vec![vec![]; n],
            own: vec![String::new(); n],
            chosen: vec![None; n],
            at: at.map(Path::to_path_buf),
        }
    }

    /// Takes out the own words that the agent has in its answer `took`. What was typed behind them since stays.
    fn taken(&mut self, took: Option<&Map<String, Value>>) {
        for (own, chosen) in self.own.iter_mut().zip(&self.chosen) {
            let Some(c) = chosen.as_ref().map(|c| c.own.as_str()).filter(|c| !c.is_empty()) else {
                continue;
            };
            let has = |v: &str| v.strip_suffix(c).is_some_and(|picks| picks.is_empty() || picks.ends_with(", "));
            if took.is_some_and(|t| t.values().any(|v| v.as_str().is_some_and(has)))
                && let Some(rest) = own.trim_start().strip_prefix(c)
            {
                *own = rest.trim_start().to_string();
            }
        }
    }

    /// [`Given::taken`] for a question that is not on screen any more, by its transcript.
    fn left(mut self) -> Self {
        let took = self.at.as_deref().and_then(|f| crate::data::transcript::answers(f, &self.use_id));
        self.taken(took.as_ref());
        self
    }

    /// What `file` holds for another question than `ask`.
    fn other(file: &Path, ask: &Ask) -> Option<Given> {
        let given: Given = serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
        (given.use_id != ask.use_id).then(|| given.left())
    }

    fn words(&self) -> String {
        let own = self.own.iter().map(|o| o.trim()).filter(|o| !o.is_empty());
        own.collect::<Vec<_>>().join("\n\n")
    }
}

/// `words` into tmux's paste list, as the end of a line that says so. Once, where another board did it just before.
fn keep(words: &str, pane: &str) -> Result<&'static str, String> {
    if words.is_empty() {
        return Ok("");
    }
    let kept = ". Your words are kept in tmux's paste list";
    if crate::data::last_kept(pane).is_some_and(|b| b == words) {
        return Ok(kept);
    }
    match crate::data::tmux_keep(words, pane) {
        Ok(_) => Ok(kept),
        Err(e) => Err(format!(", and tmux took no copy of your words: {e}")),
    }
}

impl Popup {
    /// Reads what was typed for this question before. Words for the one before it go to the paste list.
    pub(super) fn load(&mut self) {
        let old = self.both.path.clone().filter(|f| Given::other(f, &self.ask).is_some());
        if let Some(f) = old
            && let Some(_lock) = f.parent().and_then(|d| lock(d, LOCK_WAIT))
            && let Some(old) = Given::other(&f, &self.ask)
            && let Ok(kept) = keep(&old.words(), &self.pane)
        {
            let _ = std::fs::remove_file(&f); // another board's is as good
            if !kept.is_empty() {
                self.went = Went::Not("Your words for its last question are in tmux's paste list".into());
            }
        }
        self.read();
    }

    /// The cursor of each question that has own words goes to them.
    fn point_at_own(&mut self) {
        for (i, q) in self.ask.questions.iter().enumerate() {
            if !self.given.own[i].is_empty() {
                self.cur[i] = q.options.len();
            }
        }
        self.caret = self.given.own[self.step].len();
    }

    /// Whether an answer given here reaches the agent. A question takes one.
    pub(super) fn takes(&self) -> bool {
        self.open == Open::Yes && self.ended.is_none() && !self.sent()
    }

    /// Whether own words can be typed: an answer begun goes on as text also once nobody takes it, and so does what comes
    /// after a send or the end, as a person who types does not see those at once.
    pub(super) fn writes(&self) -> bool {
        self.takes() || self.past()
    }

    /// Whether the answer is on its way, the question ended, or nobody takes the words that stand there. Every letter is
    /// text then.
    fn past(&self) -> bool {
        self.sending() || self.ended.is_some() || self.lines()
    }

    /// Whether `Enter` is a new line: once the answer went out or nobody takes one, and while words stand there. A person
    /// who types several lines would else leave with one, and the next line would be keys of the board or of the pane.
    pub(super) fn lines(&self) -> bool {
        !self.takes() && self.typed()
    }

    /// Whether own words stand at any question.
    fn typed(&self) -> bool {
        self.given.own.iter().any(|o| !o.is_empty())
    }

    /// What an Enter does, the one place that says so.
    pub fn enters(&self) -> Enters {
        match () {
            _ if self.lines() && self.risks.is_none() => Enters::Line,
            _ if self.lines() || self.sending() => Enters::Nothing,
            _ if self.ended.is_some() => Enters::Back,
            _ if !self.takes() => Enters::Opens,
            _ if self.risks.is_some() || self.row() == UNLIT => Enters::Nothing,
            _ => Enters::Gives,
        }
    }

    /// Whether the row for own words has the cursor.
    pub(super) fn on_own(&self) -> bool {
        self.row() == self.ask.questions[self.step].options.len() && self.writes()
    }

    /// How many rows the question on screen has: its options, and the one for own words while they can be typed.
    pub(super) fn rows(&self) -> usize {
        self.ask.questions[self.step].options.len() + usize::from(self.writes())
    }

    /// The row the cursor is on, the only place that says so: when its row goes, the last one that is left. [`UNLIT`] while it
    /// is on none.
    pub(super) fn row(&self) -> usize {
        match self.cur[self.step] {
            UNLIT => UNLIT,
            c => c.min(self.rows().saturating_sub(1)),
        }
    }

    /// The row of question `i` that gave the reply `r`.
    fn row_of(&self, i: usize, r: &Reply) -> usize {
        let options = &self.ask.questions[i].options;
        let yes = options.iter().position(|o| o.label == r.yes);
        let pick = yes.or(r.picks.first().copied()).filter(|_| r.own.is_empty());
        pick.map_or(options.len(), |p| p.min(options.len()))
    }

    /// Takes the answers to the plan that stand in its window `now`. The cursor stays on its words, and is on none once those
    /// are gone.
    fn offer(&mut self, now: &[Choice]) {
        let had = &self.ask.questions[0].options;
        if !self.ask.plan || had == now {
            return;
        }
        let c = self.cur[0];
        self.cur[0] = match had.get(c) {
            Some(lit) => now.iter().position(|o| o == lit).unwrap_or(UNLIT),
            None if c == UNLIT => UNLIT,
            None => now.len(),
        };
        self.ask.questions[0].options = now.to_vec();
    }

    /// Whether an Enter now gives the last answer that is missing.
    pub(super) fn last(&self) -> bool {
        let others = self.given.chosen.iter().enumerate();
        others.filter(|(i, _)| *i != self.step).all(|(_, c)| c.is_some())
    }

    /// Looks whether a hook waits for the answer.
    pub(super) fn look(&mut self) {
        let store = LocalStore::at_default_root();
        self.open = match (&store, &self.at) {
            // a plan whose window in the pane has no answer that the board knows gets none here
            _ if self.ask.plan && self.ask.questions[0].options.is_empty() => Open::No,
            (Some(s), Some(at)) => answer::open(s, at, &self.ask.use_id),
            _ => Open::No,
        };
        if matches!(self.went, Went::Sending(at) if at.elapsed() > TAKEN) {
            self.went = Went::Not("The agent did not take it yet. Look at its pane".into());
        }
    }

    /// The board read the agent again, and it asks `now`; `there`: it is in the list. None while this question stays: it is
    /// the same, or it ended with a person at it who typed, or had not sent, and who leaves it with a key
    /// ([`Popup::leave`]). Until then it has the keys, or the rest of a word would be keys of the board. Else what to say of
    /// its end, which is empty where nobody was at it.
    pub fn over(&mut self, now: Option<&Ask>, there: bool) -> Option<String> {
        if self.ended.is_some() {
            return None;
        }
        if let Some(now) = now.filter(|a| a.use_id == self.ask.use_id) {
            self.offer(&now.questions[0].options);
            if self.both.unsaved {
                self.with(|_| ());
            } else {
                self.read();
            }
            self.look();
            return None;
        }
        // of two boards the first hands the words over and the file goes. The one with a person at it still shows them
        let _lock = self.both.path.as_ref().and_then(|f| lock(f.parent()?, LOCK_WAIT));
        let gone = self.both.path.as_ref().is_some_and(|f| !f.exists());
        if !(self.both.unsaved || self.on && gone) {
            self.read();
        }
        let took = self
            .at
            .as_deref()
            .and_then(|f| crate::data::transcript::answers(f, &self.ask.use_id));
        let ours = self.sent.is_some() && took == self.sent;
        // a hook that was killed left them there
        if let (Some(_), Some(at), Some(store)) = (&self.sent, &self.at, LocalStore::at_default_root()) {
            answer::clear(&store, at, &self.ask.use_id);
        }
        // typed: an Enter in the middle of it may have been meant for a new line
        let typed = self.typed();
        let (long, s) = (self.given.own[self.step].len(), self.step);
        self.given.taken(took.as_ref());
        self.caret = self.caret.saturating_sub(long - self.given.own[s].len());
        let words = self.given.words();
        if !self.on && self.sent.is_none() && words.is_empty() {
            return Some(String::new());
        }
        let who = &self.who;
        let says = match () {
            _ if ours => format!("{who} has your answer"),
            _ if !there => format!("{who} is gone"),
            _ if self.sent.is_some() && took.is_some() => format!("{who} had another answer first, so yours did not count"),
            _ if took.is_some() => format!("{who} has an answer, from its pane or another board"),
            _ if self.ask.plan => format!("{who} has moved on: the plan is no longer open"),
            _ if now.is_some() => format!("{who} has moved on to another question"),
            _ => format!("{who} has moved on: the question is no longer open"),
        };
        // an answer by number alone closes by itself
        if self.on && (typed || !self.sending()) {
            (self.ended, self.went, self.risks) = (Some(says), Went::None, None);
            return None;
        }
        Some(says + &self.keep_words())
    }

    /// The words go to tmux's paste list, as the end of a line that says so.
    fn keep_words(&self) -> String {
        match keep(&self.given.words(), &self.pane) {
            Ok(more) => {
                self.forget();
                more.into()
            }
            Err(more) => more,
        }
    }

    /// The person goes back to the board. What to say when the question had ended, or they were at words that were not sent
    /// and that nobody takes, which closes it.
    pub fn leave(&mut self) -> Option<String> {
        let late = std::mem::take(&mut self.on) && self.lines() && !self.sent();
        if self.ended.take().is_none() && !late {
            return None;
        }
        Some(self.keep_words().trim_start_matches([',', '.', ' ']).to_string())
    }

    fn forget(&self) {
        // another board may have the next question's words in it
        let mine = |f: &&PathBuf| !crate::data::readonly() && Given::other(f, &self.ask).is_none();
        if let Some(f) = self.both.path.as_ref().filter(mine) {
            let _ = std::fs::remove_file(f); // none there is as good
        }
    }

    /// The agent's name and the words of a file whose pane is closed.
    pub fn kept(text: &str) -> Option<(String, String)> {
        let given = serde_json::from_str::<Given>(text).ok()?.left();
        Some((given.who.clone(), given.words()))
    }

    fn change(&mut self, f: impl FnOnce(&mut String, &mut usize) -> usize) {
        let change = |p: &mut Self| {
            let s = p.step;
            let left = f(&mut p.given.own[s], &mut p.caret);
            // what went out stays known until the agent has it
            if p.sent() {
                return;
            }
            p.given.chosen[s] = None;
            p.went = match left {
                0 => Went::None,
                n => Went::Not(format!("The answer is full: {n} characters were left out")),
            };
        };
        // the file of one that ended may be the next question's
        if self.ended.is_some() { change(self) } else { self.with(change) }
    }

    /// The cursor goes to row `i` of the question, the one for own words being the last.
    pub(super) fn point(&mut self, i: usize) {
        let was = self.row();
        self.cur[self.step] = i;
        if was != i && !self.sent() {
            self.given.chosen[self.step] = None;
            self.went = Went::None;
        }
    }

    fn point_own(&mut self) {
        self.point(self.ask.questions[self.step].options.len());
        self.caret = self.given.own[self.step].len();
    }

    pub(super) fn pick(&mut self, i: usize) {
        self.with(|p| {
            let s = p.step;
            let picked = &mut p.given.picked[s];
            match picked.binary_search(&i) {
                Ok(at) => {
                    picked.remove(at);
                }
                Err(at) => picked.insert(at, i),
            }
            (p.given.chosen[s], p.went) = (None, Went::None);
        });
    }

    /// `s` pasted while the question is open: it goes to the own words.
    pub fn paste(&mut self, s: &str) {
        if !self.writes() {
            return;
        }
        if !self.on_own() {
            self.point_own();
        }
        let s = pasted(s, true);
        self.change(|text, cur| put(text, cur, &s));
    }

    /// Whether an answer went out for this question.
    pub fn sent(&self) -> bool {
        self.sent.is_some()
    }

    /// Whether words that went out still stand there, as it is not known that the agent has them.
    fn went_out(&self) -> bool {
        let mut rows = self.given.own.iter().zip(&self.given.chosen);
        let stands = |own: &str, c: &Reply| !c.own.is_empty() && own.trim_start().starts_with(&c.own);
        self.sent() && rows.any(|(own, c)| c.as_ref().is_some_and(|c| stands(own, c)))
    }

    pub(super) fn sending(&self) -> bool {
        matches!(self.went, Went::Sending(_))
    }

    /// A key that gives an answer, with `w` columns for own words. None for one that is not for that.
    pub(super) fn give(&mut self, k: KeyEvent, w: usize) -> Option<Step> {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if self.past() && !ctrl && matches!(k.code, KeyCode::Char(_)) && !self.on_own() {
            self.point_own();
        }
        let options = self.ask.questions[self.step].options.len();
        match k.code {
            KeyCode::Esc | KeyCode::F(_) | KeyCode::Tab | KeyCode::BackTab => return None,
            KeyCode::Up | KeyCode::Down if self.on_own() => {
                let own = &self.given.own[self.step];
                let to = vertical(own, self.caret, w, k.code == KeyCode::Up);
                if to == self.caret || own.is_empty() {
                    // the keys go on to the plan
                    return (k.code == KeyCode::Down && !self.ask.plan).then_some(Step::Stay);
                }
                self.caret = to;
            }
            _ if self.past() && !self.on_own() => return None,
            _ if self.on_own() => {
                self.change(|text, cur| edit(text, cur, k, ctrl, true));
                // the arrows scroll a plan, so the numbers are the way back to its answers
                if self.ask.plan && self.given.own[self.step].is_empty() && !self.past() {
                    self.point(UNLIT);
                }
                return Some(Step::Chose);
            }
            KeyCode::Char(c @ '1'..='9') if !ctrl => {
                let i = c as usize - '1' as usize;
                if i < options {
                    self.point(i);
                    if self.ask.questions[self.step].multi {
                        self.pick(i);
                    }
                    return Some(Step::Chose);
                }
            }
            KeyCode::Char(' ') if self.ask.questions[self.step].multi => {
                if self.row() != UNLIT {
                    self.pick(self.row());
                }
            }
            KeyCode::Char(c) if !ctrl && !c.is_whitespace() && !k.modifiers.contains(KeyModifiers::ALT) => {
                self.point_own();
                self.change(|text, cur| edit(text, cur, k, ctrl, true));
                return Some(Step::Chose);
            }
            _ => return None,
        }
        Some(Step::Stay)
    }

    /// A new line in the own words.
    pub(super) fn line(&mut self) -> Step {
        if !self.on_own() {
            self.point_own();
        }
        self.change(|text, cur| put(text, cur, "\n"));
        Step::Chose
    }

    /// Takes the answer of the question on screen, and goes to the next one without, or sends them all.
    pub(super) fn enter(&mut self) -> Step {
        let seen = self.given.clone();
        self.read();
        if seen != self.given {
            self.went = Went::Not("Another board changed your answer. Enter takes what stands here".into());
            return Step::Next;
        }
        let s = self.step;
        let q = &self.ask.questions[s];
        let own = self.given.own[s].trim().to_string();
        let reply = match (q.multi, self.on_own()) {
            (true, _) => Reply {
                picks: self.given.picked[s].clone(),
                own,
                ..Reply::default()
            },
            (false, true) => Reply { own, ..Reply::default() },
            (false, false) if self.ask.plan => Reply {
                yes: q.options.get(self.row()).map(|o| o.label.clone()).unwrap_or_default(),
                ..Reply::default()
            },
            (false, false) => Reply {
                picks: vec![self.row()],
                ..Reply::default()
            },
        };
        if reply == Reply::default() {
            let what = if q.multi {
                "Pick one or more first: a number, or space"
            } else {
                "Type your answer first, or pick one"
            };
            self.went = Went::Not(what.into());
            return Step::Stay;
        }
        self.with(|p| p.given.chosen[s] = Some(reply));
        let n = self.ask.questions.len();
        if let Some(next) = (1..n).map(|i| (s + i) % n).find(|&i| self.given.chosen[i].is_none()) {
            self.go(next);
            return Step::Next;
        }
        self.send();
        Step::Next
    }

    fn send(&mut self) {
        let replies: Vec<Reply> = self.given.chosen.iter().flatten().cloned().collect();
        let sent: Option<Map<String, Value>> = answer::answers(&self.ask, &replies);
        let store = LocalStore::at_default_root();
        let done = match (&sent, &store, &self.at) {
            _ if crate::data::readonly() => Err(Refused::Failed("COCKPIT_READONLY is set".into())),
            (Some(_), Some(store), Some(at)) => match self.refuses(at, &replies) {
                Some(why) => Err(why),
                None => answer::put(store, at, &self.ask.use_id, &replies),
            },
            (None, ..) => Err(Refused::Failed(
                "two of its questions have the same text. Answer in the pane".into(),
            )),
            _ => Err(Refused::Failed("cockpit has no state folder".into())),
        };
        self.went = match done {
            Ok(()) => {
                self.sent = sent;
                self.sent_picks = replies.into_iter().map(|r| r.picks).collect();
                Went::Sending(Instant::now())
            }
            Err(Refused::Answered) => Went::Not("Another answer went out first, so this one did not".into()),
            Err(Refused::MovedOn) => Went::Not("It has moved on, so nothing was sent".into()),
            Err(Refused::Changed) => Went::Not("Its answers changed, so nothing was sent".into()),
            Err(Refused::Hidden) => Went::Not("Its answers don't show in its pane now, so nothing was sent".into()),
            Err(Refused::TooLate) => {
                self.open = Open::Over;
                Went::None
            }
            Err(Refused::Failed(why)) => Went::Not(format!("Not sent: {why}")),
        };
    }

    /// Why the plan's window in the pane does not take `replies`: the yes that the person saw is not there, or no answer is. A plan that is not open any more is for [`answer::put`] to say.
    fn refuses(&self, at: &Path, replies: &[Reply]) -> Option<Refused> {
        if !self.ask.plan || crate::data::transcript::open_ask(at).is_none_or(|o| o.use_id != self.ask.use_id) {
            return None;
        }
        let Some(now) = crate::data::plan_answers(&self.pane, &self.ask.questions[0].text) else {
            return Some(Refused::Failed("tmux didn't answer. Try again".into()));
        };
        let yes = replies.first().map_or("", |r| &r.yes);
        match now.iter().any(|o| yes.is_empty() || o.label == yes) {
            true => None,
            false if now.is_empty() => Some(Refused::Hidden),
            false => Some(Refused::Changed),
        }
    }

    /// What stands under the answers, and whether it is bad news.
    pub(super) fn says(&self) -> (Cow<'_, str>, bool) {
        // an Enter here may be meant to send the words. Those that went out may have reached the agent
        let or = |without| match self.lines() && !self.went_out() {
            true => ". This is not sent",
            false => without,
        };
        if let Some(says) = &self.ended {
            return (format!("{says}{}", or("")).into(), false);
        }
        let (says, bad) = match (&self.went, self.open) {
            (Went::Sending(_), _) => ("Sending", false),
            (Went::Not(why), _) => (why.as_str(), true),
            (Went::Changed, _) => ("Another board changed your answer", false),
            (Went::None, Open::Yes) => ("", false),
            (Went::None, Open::Over) => return (format!("Too late to answer here{}", or(OPENS)).into(), false),
            (Went::None, Open::No) => return (format!("Answer it in its pane{}", or(OPENS)).into(), false),
        };
        (says.into(), bad)
    }

    /// Where the words of agent `pane` are kept, in the folder and for the server that the message box has.
    pub fn file_of(kept: Option<&(PathBuf, String)>, pane: &str) -> Option<PathBuf> {
        let (dir, server) = kept?;
        Some(dir.join(format!("{server}-{}.answer", pane.trim_start_matches('%'))))
    }
}

impl Shared for Popup {
    fn both(&mut self) -> &mut Both {
        &mut self.both
    }

    fn line(&self) -> Option<String> {
        let none = self.given == Given::of(&self.ask, &self.who, self.at.as_deref());
        if none { None } else { serde_json::to_string(&self.given).ok() }
    }

    fn take(&mut self, now: Option<&str>) -> bool {
        let none = Given::of(&self.ask, &self.who, self.at.as_deref());
        let given = match now.map(serde_json::from_str::<Given>) {
            None | Some(Err(_)) => none,
            Some(Ok(g)) => g,
        };
        let n = self.ask.questions.len();
        // a board that shows a newer question has the file
        if given.use_id != self.ask.use_id || [given.picked.len(), given.own.len(), given.chosen.len()] != [n; 3] {
            return false;
        }
        let was = std::mem::replace(&mut self.given, given);
        let words = was.words();
        if self.both.unsaved && words != self.given.words() && !words.is_empty() {
            if keep(&words, &self.pane).is_err() {
                self.given = was;
                return false;
            }
            self.went = Went::Not("Another board wrote here too. Your words are kept in tmux's paste list".into());
        } else if self.on && was != self.given && !self.sent() {
            self.went = Went::Changed;
        }
        self.caret = moved(&was.own[self.step], &self.given.own[self.step], self.caret);
        // Enter takes the row the cursor is on, so it goes to what the other board chose
        for (i, now) in self.given.chosen.iter().enumerate().filter(|(i, now)| was.chosen[*i] != **now) {
            if let Some(r) = now {
                self.cur[i] = self.row_of(i, r);
            }
        }
        if !self.on {
            self.point_at_own();
        }
        true
    }
}
