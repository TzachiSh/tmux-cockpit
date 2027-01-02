//! The box at the bottom of the agent's screen (#3281): a message to the agent it names. The words are in a file for each
//! agent from the first letter on, so they outlive the board, and go only when the agent has them. All boards
//! share the file ([`Shared`]). `scripts/cockpit-send` sends the words as a job of the tmux server, with the panel's checks,
//! and says beside the file how it went.

use super::both::{Both, LOCK_WAIT, Shared, lock, moved};
use crate::ask::popup::Popup;
use crate::data::{Pane, State, agents};
use crate::panel::app::{edit, pasted, put};
use crate::panel::view::{cursor_style, typed, vertical, wrap};
use crate::theme::Theme;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Paragraph};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// The columns that the border and the margins take. The words stand under the agent's name.
const AROUND: u16 = 5;
/// The most rows of words, those the box says under them counted.
const WORDS: usize = 4;
/// A sender that said nothing for so long has ended: cockpit-send pastes nothing after 20 s.
const LATE_MS: u64 = 30_000;
/// How long a claude has to write a message into its transcript.
const ARRIVES: Duration = Duration::from_secs(10);
/// How often it asks tmux whether a pane is closed.
const ASKS: Duration = Duration::from_secs(1);
/// How often it looks for words that wait for an agent that does not run.
const LOOKS: Duration = Duration::from_secs(2);

/// Who the message is for, as the pane was when its first letter was typed.
#[derive(Clone, Debug, Default, PartialEq)]
struct Who {
    /// the line of `panel-claude`, empty when no hook named a claude that runs
    claude: String,
    cmd: String,
    folder: String,
}

impl Who {
    fn of(p: &Pane) -> Who {
        let named = super::is_session_id(&p.sess) && agents::alive(&p.claude);
        Who {
            claude: if named {
                format!("{} {}", p.claude, crate::data::claude_id_of(&p.pid, &p.sess))
            } else {
                String::new()
            },
            cmd: p.cmd.clone(),
            folder: p.dir.clone(),
        }
    }

    /// Whether it is still who `now` is. A claude moves its folder and its command's name as it works.
    fn is(&self, now: &Who) -> bool {
        if self.claude.is_empty() {
            self == now
        } else {
            self.claude == now.claude
        }
    }
}

/// What the box says of words that may have reached the agent.
const DOUBT: &str = "Cockpit can't see whether it was sent. Look at its screen. Your words are kept";

/// What the file of an agent holds.
#[derive(Clone, Debug, Default, PartialEq)]
struct Kept {
    pane: String,
    who: Who,
    /// when `sent` was sent, in milliseconds, or 0
    at: u64,
    /// the words of the send under way. With no send under way, words that went out with no sign that the agent
    /// has them ([`Kept::doubt`])
    sent: String,
    /// the agent's name, for when its pane is closed
    name: String,
    text: String,
}

impl Kept {
    fn line(&self) -> Option<String> {
        let at = self.at.to_string();
        let first = [
            &self.pane,
            &self.who.claude,
            &self.who.cmd,
            &self.who.folder,
            &at,
            &self.sent,
            &self.name,
        ];
        let first = first.iter().map(|f| format!("{f}\0")).collect::<String>();
        (self.at > 0 || !self.text.is_empty()).then(|| first + &self.text)
    }

    fn of(line: &str) -> Option<Kept> {
        let f: Vec<&str> = line.splitn(8, '\0').collect();
        let [pane, claude, cmd, folder, at, sent, name, text] = f[..] else {
            return None;
        };
        Some(Kept {
            pane: pane.into(),
            who: Who {
                claude: claude.into(),
                cmd: cmd.into(),
                folder: folder.into(),
            },
            at: at.parse().ok()?,
            sent: sent.into(),
            name: name.into(),
            text: text.into(),
        })
    }

    /// Whether its arrival can be seen: a command of claude's own is no turn, and cockpit reads no other agent's transcript.
    fn seen(&self) -> bool {
        !self.who.claude.is_empty() && !self.sent.starts_with(['/', '!'])
    }

    /// What `said`, the sender's file, says of the send under way. None: nothing yet.
    fn verdict(&self, said: &str) -> Option<Went> {
        let said = said.trim_end().strip_prefix(&format!("{} ", self.at)).unwrap_or("");
        let (word, why) = said.split_once(' ').unwrap_or((said, ""));
        Some(match word {
            "arrived" => Went::Well("It arrived"),
            "queued" => Went::Well("It arrived. It is working, so it reads this when it can"),
            "sent" if !self.seen() => Went::Well("Sent"),
            "unseen" => Went::Doubt("Sent, but I can't see that it arrived. Look at its screen. Your words are kept"),
            "gone" => Went::Not("It is gone. Your words are kept".into()),
            "asks" => Went::Not("It waits for an answer. Your words are kept".into()),
            "typed" => Went::Not("Something is typed there already. Your words are kept. esc, then Enter opens it".into()),
            "text" => Went::Not("Your words are in its box, but nothing pressed Enter there. esc, then Enter opens it".into()),
            "no" => Went::Not(format!("Not sent: {why}. Your words are kept")),
            _ if now_ms().saturating_sub(self.at) > LATE_MS => Went::Doubt(DOUBT),
            "sent" => Went::Sent,
            _ => return None,
        })
    }

    /// Whether the words went out once with no sign that the agent has them, and stand as they went. The file keeps
    /// that, so the box says it on every board and after tmux restarts, and no second Enter sends them unwarned.
    fn doubt(&self) -> bool {
        self.at == 0 && !self.sent.is_empty() && self.text.starts_with(self.sent.as_str())
    }

    /// The words that the agent does not have, when the file's sender said `said`: those it has are not a person's
    /// to send again.
    fn left(&self, said: &str) -> &str {
        let has = self.at > 0 && matches!(self.verdict(said), Some(Went::Well(_)));
        let rest = self.text.strip_prefix(self.sent.as_str()).filter(|_| has);
        rest.map_or(self.text.as_str(), str::trim_start)
    }
}

/// How the last send went.
#[derive(Clone, Debug, Default, PartialEq)]
enum Went {
    #[default]
    None,
    /// under way: the sender has not said
    Sending,
    /// under way: the Enter went, and the transcript does not show it yet
    Sent,
    /// it is over, and this is what the box says
    Well(&'static str),
    /// it is over, and the words are still here
    Not(String),
    /// it is over, and nothing shows whether the agent has the words, which are still here
    Doubt(&'static str),
}

/// The conversations that run in `ps`, the board's own read of the panes ([`Pane::holds`]).
fn holds(ps: &[Pane]) -> Vec<String> {
    ps.iter().filter(|p| !p.holds.is_empty()).map(|p| p.holds.clone()).collect()
}

/// The file that a sender keeps beside the message file `of`, whose name ends in `end`.
fn beside(of: &Path, end: &str) -> PathBuf {
    let mut path = of.as_os_str().to_owned();
    path.push(end);
    path.into()
}

/// A message file goes, with what its sender said of the send at `at` and the text it kept for tmux.
fn drop_file(path: &Path, at: u64) {
    for f in [path.to_path_buf(), beside(path, ".said"), beside(path, &format!(".{at}.job"))] {
        let _ = std::fs::remove_file(f); // none there is as good
    }
}

/// What a key did to the box.
#[derive(Debug, PartialEq, Eq)]
pub enum Did {
    Stays,
    /// the box asks for one more Enter, and one held down is none
    Asks,
    Leaves,
    /// the key is the board's
    Pass,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    /// the folder of the files, and the server's pid, as another server has a pane of the same id
    files: Option<(PathBuf, String)>,
    kept: Kept,
    name: String,
    cur: usize,
    writes: bool,
    went: Went,
    /// how many characters of the last paste were left out
    full: usize,
    both: Both,
    /// the agent is not on the board now
    gone: bool,
    /// the agents of the last look for words whose pane is closed
    looked: Option<Vec<String>>,
    /// when it asked tmux for its panes last
    asked: Option<Instant>,
    /// what the board's note is to say
    note: Option<String>,
    /// what the board is to tell, where nothing went wrong
    told: Vec<String>,
    /// the conversation whose words from before a restart were looked for
    sought: Option<String>,
    /// the agents that words from before a restart wait for, and when they were looked for
    waits: (Vec<String>, Option<Instant>),
}

fn now_ms() -> u64 {
    UNIX_EPOCH.elapsed().map_or(0, |d| d.as_millis() as u64)
}

impl Message {
    /// Finds the folder of the files. Without one the words last as long as the board.
    pub fn start(&mut self) {
        let var = |n| std::env::var(n).ok();
        let root = crate::store::state_root(var("XDG_STATE_HOME").as_deref(), var("HOME").as_deref());
        self.files = root.zip(crate::kept::mark()).map(|(r, s)| (r.join("panel"), s));
        if let Some((dir, server)) = &self.files
            && dir.is_dir()
            && let Some(_lock) = lock(dir, LOCK_WAIT)
        {
            crate::kept::old_name(dir, server);
        }
    }

    /// The names and paths in the folder of the files.
    fn all(&self) -> Vec<(String, PathBuf)> {
        let dir = self.files.as_ref().and_then(|(d, _)| std::fs::read_dir(d).ok());
        let all = dir.into_iter().flatten().flatten();
        all.map(|e| (e.file_name().to_string_lossy().into_owned(), e.path())).collect()
    }

    /// What the board's note is to say, once.
    pub fn note(&mut self) -> Option<String> {
        self.note.take()
    }

    /// What the board is to tell, once, where nothing went wrong: the next one, as one look may have two.
    pub fn told(&mut self) -> Option<String> {
        (!self.told.is_empty()).then(|| self.told.remove(0))
    }

    /// The folder that keeps what is typed, and the server ([`crate::kept::mark`]).
    pub(crate) fn files(&self) -> Option<&(PathBuf, String)> {
        self.files.as_ref()
    }

    /// The agent a person writes to, whose screen stays.
    pub fn writes(&self) -> Option<&str> {
        self.writes.then_some(self.kept.pane.as_str())
    }

    /// Goes into the box, when it has an agent.
    pub fn enter(&mut self) {
        self.writes = !self.kept.pane.is_empty() && !self.gone;
        self.cur = self.kept.text.len();
    }

    pub fn leave(&mut self) {
        if std::mem::take(&mut self.writes) && self.gone {
            self.looked = None;
        }
        if self.both.unsaved {
            self.with(|_| ());
        }
        // the next agent takes this one's place here, or the board closes
        if std::mem::take(&mut self.both.unsaved) && !self.kept.text.trim().is_empty() {
            self.note = Some(match crate::data::tmux_keep(&self.kept.text, &self.kept.pane) {
                Ok(_) => "Cockpit could not write your message to its file. It is in tmux's paste list".into(),
                Err(e) => format!("Cockpit could not keep your message, and tmux took no copy of it: {e}"),
            });
        }
    }

    /// Follows the agent whose screen shows, what other boards write to it, and how a send went. True when the box changed.
    pub fn tick(&mut self, ps: &[Pane], shown: Option<&str>, th: &Theme) -> bool {
        let was = (
            self.went.clone(),
            self.name.clone(),
            self.kept.clone(),
            self.gone,
            self.waits.0.clone(),
        );
        if let Some(id) = shown.filter(|id| !self.writes && *id != self.kept.pane) {
            self.leave();
            self.load(id);
        } else if self.both.unsaved {
            self.with(|_| ());
        } else {
            self.read();
        }
        self.hear();
        match ps.iter().find(|p| p.id == self.kept.pane) {
            Some(p) => {
                (self.name, self.gone) = (p.full_label().name(&th.g), false);
                self.back(p);
            }
            None => self.gone = !self.kept.pane.is_empty(),
        }
        self.closed(ps);
        self.look(ps);
        // what `told` holds may wait behind another note, and the board draws when it takes it
        self.note.is_some()
            || was
                != (
                    self.went.clone(),
                    self.name.clone(),
                    self.kept.clone(),
                    self.gone,
                    self.waits.0.clone(),
                )
    }

    /// The agents that words from before a restart wait for, as they do not run (#3428). The board names them.
    pub fn waits(&self) -> &[String] {
        &self.waits.0
    }

    fn look(&mut self, ps: &[Pane]) {
        if self.waits.1.is_some_and(|t| t.elapsed() < LOOKS) {
            return;
        }
        let Some((dir, server)) = &self.files else { return };
        let named = |path: &Path, text: &str| {
            let k = Kept::of(text)?;
            let id = crate::kept::conversation(&k.who.claude)?.to_string();
            let said = std::fs::read_to_string(beside(path, ".said")).unwrap_or_default();
            (!k.left(&said).is_empty()).then_some((id, k.name))
        };
        self.waits = (crate::kept::waiting(dir, server, &holds(ps), named), Some(Instant::now()));
    }

    /// The words that were typed for the conversation of `p` under a server that is gone come back into its box
    /// (#3428). Once for each conversation the pane has, and only into a box with no words. A file whose words the
    /// agent has, as its sender said, goes and is none of them. A send that was under way comes back as one, with
    /// what its sender said, so the box says how it went and keeps only the words the agent does not have. The agent
    /// behind the words stays the one they were typed for, so a send asks once more, as for any box whose agent changed.
    fn back(&mut self, p: &Pane) {
        if self.sought.as_deref() == Some(p.sess.as_str()) || !super::is_session_id(&p.sess) {
            return;
        }
        self.sought = Some(p.sess.clone());
        let (Some((dir, server)), Some(to)) = (self.files.clone(), self.both.path.clone()) else {
            return;
        };
        if !self.kept.text.is_empty() {
            return;
        }
        let Some(_lock) = lock(&dir, LOCK_WAIT) else {
            self.sought = None;
            return;
        };
        // another board may have written the first letter while this one waited
        if to.exists() {
            return;
        }
        let of = |path: &Path, text: &str| {
            let k = Kept::of(text)?;
            let id = crate::kept::conversation(&k.who.claude)?.to_string();
            let said = std::fs::read_to_string(beside(path, ".said")).unwrap_or_default();
            let left = k.left(&said).to_string();
            if left.is_empty() {
                drop_file(path, k.at);
                return None;
            }
            Some((id, (k, left)))
        };
        let left = crate::kept::left_over(&dir, &server);
        let Some(((from, (k, _)), older)) = crate::kept::for_conversation(left, "message", &p.sess, of) else {
            return;
        };
        let k = Kept {
            pane: self.kept.pane.clone(),
            ..k
        };
        let Some(line) = k.line() else { return };
        match super::write_own(&to, line.as_bytes()) {
            Ok(()) => {
                let _ = std::fs::rename(beside(&from, ".said"), beside(&to, ".said")); // none: the sender said nothing
                drop_file(&from, k.at); // a file that stays is seen as another's words, and waits
                for (path, (old, words)) in older {
                    let took = crate::data::tmux_keep(&words, &self.kept.pane);
                    self.note = Some(match &took {
                        Ok(_) => format!("{} had older words too. They are kept in tmux's paste list", old.name),
                        Err(e) => format!("{} had older words too, and tmux took no copy of them: {e}", old.name),
                    });
                    if took.is_ok() {
                        drop_file(&path, old.at); // else the next look hands over a second copy
                    }
                }
                self.read();
            }
            Err(e) => super::log(&format!("cockpit-tui: board: words from before a restart did not come back: {e}")),
        }
    }

    fn beside(&self, end: &str) -> Option<PathBuf> {
        Some(beside(self.both.path.as_ref()?, end))
    }

    fn load(&mut self, id: &str) {
        let file = |(dir, server): &(PathBuf, String)| dir.join(format!("{server}-{}.message", id.trim_start_matches('%')));
        *self = Message {
            both: Both::at(self.files.as_ref().map(file)),
            files: self.files.take(),
            looked: self.looked.take(),
            waits: std::mem::take(&mut self.waits),
            asked: self.asked,
            note: self.note.take(),
            told: std::mem::take(&mut self.told),
            kept: Kept {
                pane: id.into(),
                ..Kept::default()
            },
            ..Message::default()
        };
        self.read();
    }

    fn said(&self) -> String {
        self.beside(".said")
            .and_then(|f| std::fs::read_to_string(f).ok())
            .unwrap_or_default()
    }

    /// The send is over, and a new one can start. What the sender said stays for another board. The words that
    /// went stay known when it ended in `doubt`.
    fn close(&mut self, doubt: bool) {
        if let Some(f) = self.beside(&format!(".{}.job", self.kept.at)) {
            let _ = std::fs::remove_file(f); // none there is as good
        }
        self.kept.at = 0;
        if !doubt {
            self.kept.sent.clear();
        }
    }

    fn under_way(&self) -> bool {
        matches!(self.went, Went::Sending | Went::Sent)
    }

    /// What the sender says of the send under way.
    fn hear(&mut self) {
        let went = if self.under_way() { self.kept.verdict(&self.said()) } else { None };
        match went {
            None => {}
            Some(Went::Sent) => self.went = Went::Sent,
            Some(went) => {
                let at = self.kept.at;
                self.with(|s| {
                    // else another board was first
                    if s.kept.at == at {
                        s.over(went);
                    }
                });
            }
        }
    }

    /// The send went as `went`. The words that the agent has go, and what was typed behind them since stays.
    fn over(&mut self, went: Went) {
        if let (Went::Well(_), Some(rest)) = (&went, self.kept.text.strip_prefix(self.kept.sent.as_str())) {
            let rest = rest.trim_start().to_string();
            self.cur = self.cur.saturating_sub(self.kept.text.len() - rest.len());
            self.kept.text = rest;
        }
        self.close(matches!(went, Went::Doubt(_)));
        self.went = went;
    }

    /// No way leads back to the words for a pane that is closed, so tmux's paste list gets them, as those of the panel. The
    /// file goes once tmux took them, so of two boards one does it. Words being written stay until `esc`. The same for
    /// the words of a server that is gone which name no conversation: a shell's, and an answer, whose question went
    /// with its server. Those that name one wait for it ([`Self::back`]): the pane that runs it takes them however old
    /// they are, and for one that no pane runs they go by their age ([`crate::kept::aged`]).
    fn closed(&mut self, ps: &[Pane]) {
        let ids: Vec<String> = ps.iter().map(|p| p.id.clone()).collect();
        if self.looked.as_ref() == Some(&ids) || crate::data::readonly() {
            return;
        }
        // the first look decides by age, and nobody can say yet whether such a row's conversation runs
        if self.looked.is_none() && ps.iter().any(|p| p.looks) {
            return;
        }
        let Some((dir, server)) = self.files.clone() else { return };
        let of = |name: &str| {
            let (id, kind) = name.strip_prefix(&server)?.strip_prefix('-')?.split_once('.')?;
            matches!(kind, "message" | "answer").then(|| format!("%{id}"))
        };
        let all = self.all().into_iter().filter_map(|(name, path)| Some((of(&name)?, path)));
        let all: Vec<_> = all.filter(|(id, _)| !ids.contains(id) && self.writes() != Some(id)).collect();
        let left = || {
            let _lock = lock(&dir, Duration::ZERO)?;
            let left = crate::kept::left_over(&dir, &server).into_iter();
            let left = left.filter_map(|f| Some((format!("%{}", f.pane("message").or(f.pane("answer"))?), f.path)));
            Some(left.collect::<Vec<_>>())
        };
        if self.looked.is_none()
            && let Some(_lock) = lock(&dir, Duration::ZERO)
            && crate::kept::old_temps(&dir)
        {
            self.told
                .push("In tmux's paste list: words that an interrupted write left, after 30 days".into());
        }
        let left = if self.looked.is_none() {
            left().unwrap_or_default()
        } else {
            Vec::new()
        };
        if !all.is_empty() || !left.is_empty() {
            // a send to such a pane may go on for a while, and the board's loop comes here many times a second
            if self.asked.is_some_and(|t| t.elapsed() < ASKS) {
                return;
            }
            self.asked = Some(Instant::now());
            let Some(panes) = crate::data::tmux(&["list-panes", "-a", "-F", "#{pane_id}"]) else {
                return;
            };
            let closed = all.iter().filter(|(id, _)| panes.lines().all(|p| p != id)).map(|f| (f, false));
            let mut aged: Vec<String> = Vec::new();
            let runs = holds(ps);
            for ((id, path), before) in closed.chain(left.iter().map(|f| (f, true))) {
                let Some(_lock) = lock(&dir, Duration::ZERO) else {
                    return;
                };
                let text = match std::fs::read_to_string(path) {
                    Ok(text) => text,
                    // another board took it meanwhile
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(e) => {
                        let name = path.display();
                        super::log(&format!(
                            "cockpit-tui: board: {name}, for a pane that is gone, can't be read, it stays: {e}"
                        ));
                        continue;
                    }
                };
                let said = std::fs::read_to_string(beside(path, ".said")).unwrap_or_default();
                let mut waited = false;
                let (name, words, at) = match Kept::of(&text) {
                    Some(kept) if before && crate::kept::conversation(&kept.who.claude).is_some() => {
                        let id = crate::kept::conversation(&kept.who.claude).unwrap_or_default();
                        if !crate::kept::aged(path, id, Some(&runs[..])) {
                            continue;
                        }
                        waited = true;
                        (kept.name.clone(), kept.left(&said).to_string(), kept.at)
                    }
                    // its sender still says how it went
                    Some(kept) if kept.at > 0 && now_ms().saturating_sub(kept.at) <= LATE_MS => return,
                    Some(kept) => (kept.name.clone(), kept.left(&said).to_string(), kept.at),
                    None => match Popup::kept(&text) {
                        Some((name, words)) => (name, words, 0),
                        // a file that was cut short: a person gets all that is in it
                        None => ("An agent".into(), text.replace('\0', "\n"), 0),
                    },
                };
                let took = words.trim().is_empty() || {
                    let took = crate::data::tmux_keep(&words, id);
                    let why = match (waited, before) {
                        (true, _) => "did not run for 30 days",
                        (_, true) => "ran before tmux restarted",
                        _ => "is gone",
                    };
                    match &took {
                        // nothing went wrong: the time is up
                        Ok(_) if waited => {
                            aged.push(name.clone());
                            let said = match &aged[..] {
                                [one] => format!("{one}'s words are in tmux's paste list, after 30 days"),
                                all => format!("Words for {} agents are in tmux's paste list, after 30 days", all.len()),
                            };
                            // one note for all of them, after what the look already has to say
                            if aged.len() > 1 {
                                self.told.pop();
                            }
                            self.told.push(said);
                        }
                        Ok(_) => self.note = Some(format!("{name} {why}. Your words are kept in tmux's paste list")),
                        Err(e) => self.note = Some(format!("{name} {why}, and tmux took no copy of your words: {e}")),
                    }
                    took.is_ok()
                };
                if took {
                    drop_file(path, at); // else the next look hands over a second copy
                }
            }
        }
        self.looked = Some(ids);
    }

    /// `s` pasted into the box, for the agent `p`.
    pub fn paste(&mut self, s: &str, p: Option<&Pane>) {
        let s = pasted(s, true);
        self.change(p, |text, cur| put(text, cur, &s));
    }

    fn change(&mut self, p: Option<&Pane>, f: impl FnOnce(&mut String, &mut usize) -> usize) {
        self.with(|s| {
            // the first words are for who runs in the pane now
            if let Some(p) = p.filter(|_| s.kept.text.is_empty()) {
                (s.kept.who, s.kept.name) = (Who::of(p), s.name.clone());
            }
            let was = s.kept.text.clone();
            s.full = f(&mut s.kept.text, &mut s.cur);
            if was != s.kept.text && !s.under_way() {
                s.went = Went::None;
                // words that no longer stand as they went are new ones
                if !s.kept.doubt() {
                    s.kept.sent.clear();
                }
            }
        });
    }

    /// A key while a person writes to the agent `p`, none when it is gone, in a box `w` columns wide.
    pub fn key(&mut self, k: KeyEvent, p: Option<&Pane>, w: u16) -> Did {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let w = usize::from(w.saturating_sub(AROUND));
        match k.code {
            KeyCode::F(1) => return Did::Pass,
            KeyCode::Esc => {
                self.leave();
                return Did::Leaves;
            }
            KeyCode::Tab | KeyCode::BackTab => {}
            KeyCode::Up | KeyCode::Down => self.cur = vertical(&self.kept.text, self.cur, w, k.code == KeyCode::Up),
            KeyCode::Enter if k.modifiers.is_empty() => return self.send(p),
            _ => self.change(p, |text, cur| edit(text, cur, k, ctrl, true)),
        }
        Did::Stays
    }

    fn send(&mut self, p: Option<&Pane>) -> Did {
        let Some(p) = p.filter(|_| !self.under_way() && !self.kept.text.trim().is_empty()) else {
            return Did::Stays;
        };
        let (who, read, mut asks, mut ours) = (Who::of(p), self.kept.text.clone(), None, None);
        self.with(|s| {
            if s.kept.at > 0 {
                return; // another board sends them
            }
            if s.kept.text != read {
                asks = Some("Another board changed your words. Enter sends what stands here");
            } else if !s.kept.who.is(&who) {
                s.kept.who = who;
                asks = Some("What runs there changed since you began to write. Enter sends it there");
            } else {
                (s.kept.at, s.kept.sent) = (now_ms(), read);
                ours = Some(s.kept.at);
                s.went = Went::Sending;
            }
        });
        if let Some(asks) = asks {
            self.went = Went::Not(asks.into());
            return Did::Asks;
        }
        let Some(at) = ours else { return Did::Stays };
        if let Err(why) = self.start_send() {
            self.with(|s| {
                if s.kept.at == at {
                    s.over(Went::Not(format!("Not sent: {why}. Your words are kept")));
                }
            });
        }
        Did::Stays
    }

    fn start_send(&self) -> Result<(), String> {
        if crate::data::readonly() {
            return Err("COCKPIT_READONLY is set".into());
        }
        let file = self.both.path.as_ref().ok_or("cockpit has no state folder to keep it in")?;
        if self.both.unsaved {
            return Err("cockpit could not keep it first".into());
        }
        let quote = crate::msg::sh_quote;
        let cmd = format!(
            "\"${{TMUX_COCKPIT_DIR:?}}/scripts/cockpit-send\" {} {}",
            quote(file.to_str().ok_or("the state folder's name is not text")?),
            self.kept.at
        );
        Ok(crate::data::start_job(&cmd)?)
    }

    /// The rows the box asks for, `w` columns wide, over the agent `p`.
    pub fn rows(&self, w: u16, p: Option<&Pane>, th: &Theme) -> u16 {
        self.lines(usize::from(w.saturating_sub(AROUND)), p, th).len() as u16 + 2
    }

    fn says(&self, p: Option<&Pane>) -> (String, bool) {
        let (says, bad) = match &self.went {
            Went::Sending => ("Sending", false),
            Went::Sent => ("Sent. Not seen by the agent yet", false),
            _ if self.full > 0 => return (format!("The box is full: {} characters were left out", self.full), true),
            _ if self.gone && self.writes => {
                return (format!("{} is gone. esc keeps your words in tmux's paste list", self.name), true);
            }
            _ if self.gone => return (format!("{} is gone", self.name), true),
            // first: the words may be with the agent already, whatever it does now
            Went::None if self.kept.doubt() => (DOUBT, true),
            Went::None if self.writes && p.is_some_and(|p| p.state == State::Running) => {
                ("It is working, so it reads this when it can", false)
            }
            Went::None => ("", false),
            Went::Doubt(says) => (*says, true),
            Went::Well(says) => (*says, false),
            Went::Not(why) => (why.as_str(), true),
        };
        (says.into(), bad)
    }

    fn lines(&self, w: usize, p: Option<&Pane>, th: &Theme) -> Vec<Line<'static>> {
        let (dim, text) = (Style::new().fg(th.meta), Style::new().fg(th.value));
        let (says, bad) = self.says(p);
        let said = Style::new().fg(if bad { th.needs } else { th.meta });
        // why it was not sent always stands whole, and the words give way to it
        let says: Vec<Line> = match says.as_str() {
            "" => vec![],
            s => wrap(s, w).into_iter().map(|l| Line::styled(l, said)).collect(),
        };
        let mut out = vec![];
        if self.writes {
            let (all, at) = typed(&th.g, &self.kept.text, self.cur, w, text, cursor_style(th));
            let most = WORDS.saturating_sub(says.len()).max(1);
            let from = (at + 1).saturating_sub(most);
            out.extend(all.into_iter().skip(from).take(most));
        } else if let Some(first) = self.kept.text.lines().find(|l| !l.trim().is_empty()) {
            out.push(Line::styled(th.g.trunc(first, w), text));
        } else if says.is_empty() {
            out.push(Line::styled(format!("{} to write", th.g.key_tab), dim));
        }
        out.extend(says);
        out
    }

    pub fn draw(&self, f: &mut Frame, at: Rect, p: Option<&Pane>, th: &Theme) {
        let color = Style::new().fg(if self.writes { th.accent } else { th.meta });
        let title = format!(" Message to {} ", self.name);
        let title = th.g.trunc(&title, usize::from(at.width.saturating_sub(4)));
        let block = Block::bordered()
            .border_set(th.g.round)
            .border_style(color)
            .title(Line::styled(title, color.add_modifier(Modifier::BOLD)));
        let inner = block.inner(at);
        f.render_widget(block, at);
        let text = Rect {
            x: inner.x + 2,
            width: inner.width.saturating_sub(AROUND - 2),
            ..inner
        };
        f.render_widget(Paragraph::new(self.lines(usize::from(text.width), p, th)), text);
    }
}

impl Shared for Message {
    fn both(&mut self) -> &mut Both {
        &mut self.both
    }

    fn line(&self) -> Option<String> {
        self.kept.line()
    }

    fn take(&mut self, now: Option<&str>) -> bool {
        let kept = now.and_then(Kept::of).filter(|k| k.pane == self.kept.pane);
        let kept = kept.unwrap_or_else(|| Kept {
            pane: self.kept.pane.clone(),
            ..Kept::default()
        });
        // words of this box that the file never took
        let mine = &self.kept.text;
        if self.both.unsaved && *mine != kept.text && !mine.trim().is_empty() {
            if let Err(e) = crate::data::tmux_keep(mine, &self.kept.pane) {
                super::log(&format!("cockpit-tui: board: tmux took no copy of a message: {e}"));
                return false;
            }
            self.note = Some("Another board wrote here too. Your words are kept in tmux's paste list".into());
        }
        let was = std::mem::replace(&mut self.kept, kept);
        let text = &self.kept.text;
        self.cur = moved(&was.text, text, self.cur);
        self.went = if self.kept.at > 0 {
            if self.kept.at == was.at { self.went.clone() } else { Went::Sending }
        } else if was.at > 0 {
            was.verdict(&self.said()).unwrap_or_default()
        } else if *text == was.text {
            self.went.clone()
        } else if self.writes {
            Went::Well("Another board changed your words")
        } else {
            Went::None
        };
        true
    }
}

/// `cockpit-tui message-arrived %N <ms>`, with a message on stdin that was sent to the claude of the pane at that time:
/// 0 when its transcript has it as a turn, 1 as one that waits, 4 when neither came in [`ARRIVES`], 2 for a usage error.
pub fn arrived_main(args: &[String]) -> i32 {
    let (pane, since) = match args {
        [pane, ms] if super::is_pane_id(pane) => (pane.as_str(), ms.parse::<u64>().ok()),
        _ => ("", None),
    };
    let mut text = String::new();
    let read = std::io::Read::read_to_string(&mut std::io::stdin(), &mut text);
    let (Some(since), Ok(_)) = (since, read) else {
        crate::out::err_line("usage: cockpit-tui message-arrived %N <milliseconds> < <message>");
        return 2;
    };
    use crate::data::transcript::{Took, file, took};
    let end = std::time::Instant::now() + ARRIVES;
    while std::time::Instant::now() < end {
        // a claude writes the file with its first message, so in its first turn no hook has named it on the pane yet
        let path = file(pane, "").ok().flatten();
        match path.and_then(|p| took(&p, since / 1000, text.trim_end())) {
            Some(Took::Turn) => return 0,
            Some(Took::Queued) => return 1,
            None => std::thread::sleep(Duration::from_millis(250)),
        }
    }
    4
}
