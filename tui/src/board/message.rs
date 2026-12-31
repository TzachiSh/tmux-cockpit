//! The box at the bottom of the agent's screen (#3281): a message to the agent it names. The words are in a file for each
//! agent from the first letter on, so they outlive the board, and go only when the agent has them. `scripts/cockpit-send`
//! sends them as a job of the tmux server, with the panel's checks, and says beside the file how it went.

use super::write_own;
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
use std::path::PathBuf;
use std::time::{Duration, UNIX_EPOCH};

/// The columns that the border and the margins take. The words stand under the agent's name.
const AROUND: u16 = 5;
/// The most rows of words, those the box says under them counted.
const WORDS: usize = 4;
/// A sender that said nothing for so long has ended.
const LATE_MS: u64 = 30_000;
/// How long a claude has to write a message into its transcript.
const ARRIVES: Duration = Duration::from_secs(10);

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

/// What the file of an agent holds.
#[derive(Clone, Debug, Default, PartialEq)]
struct Kept {
    pane: String,
    who: Who,
    /// when `sent` was sent, in milliseconds, or 0
    at: u64,
    sent: String,
    text: String,
}

impl Kept {
    fn line(&self) -> String {
        let at = self.at.to_string();
        let first = [&self.pane, &self.who.claude, &self.who.cmd, &self.who.folder, &at, &self.sent];
        first.iter().map(|f| format!("{f}\0")).collect::<String>() + &self.text
    }

    fn of(line: &str) -> Option<Kept> {
        let f: Vec<&str> = line.splitn(7, '\0').collect();
        let [pane, claude, cmd, folder, at, sent, text] = f[..] else {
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
            text: text.into(),
        })
    }

    /// Whether its arrival can be seen: a command of claude's own is no turn, and cockpit reads no other agent's transcript.
    fn seen(&self) -> bool {
        !self.who.claude.is_empty() && !self.sent.starts_with(['/', '!'])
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
    /// the file does not have all of it yet
    unsaved: bool,
    /// its pane is gone, and tmux's paste list got these words
    gone: Option<String>,
}

fn now_ms() -> u64 {
    UNIX_EPOCH.elapsed().map_or(0, |d| d.as_millis() as u64)
}

impl Message {
    /// Finds the folder of the files. Without one the words last as long as the board.
    pub fn start(&mut self) {
        let var = |n| std::env::var(n).ok();
        let root = crate::store::state_root(var("XDG_STATE_HOME").as_deref(), var("HOME").as_deref());
        let server = crate::data::tmux(&["display-message", "-p", "#{pid}"]).map(|s| s.trim().to_string());
        let server = server.filter(|s| !s.is_empty());
        self.files = root.zip(server).map(|(r, s)| (r.join("panel"), s));
    }

    /// The folder that keeps what is typed, and the server's pid.
    pub(crate) fn files(&self) -> Option<&(PathBuf, String)> {
        self.files.as_ref()
    }

    /// The agent a person writes to, whose screen stays.
    pub fn writes(&self) -> Option<&str> {
        self.writes.then_some(self.kept.pane.as_str())
    }

    /// Goes into the box, when it has an agent.
    pub fn enter(&mut self) {
        self.writes = !self.kept.pane.is_empty() && self.gone.is_none();
        self.cur = self.kept.text.len();
    }

    pub fn leave(&mut self) {
        self.writes = false;
        self.save();
        self.hand_over();
    }

    /// Follows the agent whose screen shows, reads how a send went, and keeps what was typed. True when the box changed.
    pub fn tick(&mut self, ps: &[Pane], shown: Option<&str>, th: &Theme) -> bool {
        let was = (self.went.clone(), self.name.clone(), self.kept.pane.clone(), self.kept.text.len());
        if let Some(id) = shown.filter(|id| !self.writes && *id != self.kept.pane) {
            self.leave();
            self.load(id);
        }
        self.hear();
        match ps.iter().find(|p| p.id == self.kept.pane) {
            Some(p) => self.name = p.full_label().name(&th.g),
            None => self.hand_over_gone(),
        }
        self.save();
        was != (self.went.clone(), self.name.clone(), self.kept.pane.clone(), self.kept.text.len())
    }

    fn file(&self) -> Option<PathBuf> {
        let (dir, server) = self.files.as_ref()?;
        Some(dir.join(format!("{server}-{}.message", self.kept.pane.trim_start_matches('%'))))
    }

    fn beside(&self, end: &str) -> Option<PathBuf> {
        let mut path = self.file()?.into_os_string();
        path.push(end);
        Some(path.into())
    }

    fn load(&mut self, id: &str) {
        *self = Message {
            files: self.files.take(),
            kept: Kept {
                pane: id.into(),
                ..Kept::default()
            },
            ..Message::default()
        };
        let read = self.file().and_then(|f| std::fs::read_to_string(f).ok());
        if let Some(kept) = read.and_then(|t| Kept::of(&t)).filter(|k| k.pane == id) {
            self.went = if kept.at > 0 { Went::Sending } else { Went::None };
            self.kept = kept;
        }
    }

    fn save(&mut self) {
        if !std::mem::take(&mut self.unsaved) || crate::data::readonly() {
            return;
        }
        let Some(file) = self.file() else { return };
        if self.kept.text.is_empty() && self.kept.at == 0 {
            let _ = std::fs::remove_file(file); // none there is as good
        } else if let Err(e) = write_own(&file, self.kept.line().as_bytes()) {
            super::log(&format!("cockpit-tui: board: a message is not kept: {e}"));
        }
    }

    /// The send is over: its files go, and a new one can start.
    fn close(&mut self) {
        for end in [".said".to_string(), format!(".{}.job", self.kept.at)] {
            if let Some(f) = self.beside(&end) {
                let _ = std::fs::remove_file(f); // none there is as good
            }
        }
        (self.kept.at, self.kept.sent) = (0, String::new());
        self.unsaved = true;
    }

    /// The agent has the words. What was typed behind them since stays.
    fn arrived(&mut self, says: &'static str) {
        if let Some(rest) = self.kept.text.strip_prefix(self.kept.sent.as_str()) {
            let rest = rest.trim_start().to_string();
            self.cur = self.cur.saturating_sub(self.kept.text.len() - rest.len());
            self.kept.text = rest;
        }
        self.close();
        self.went = Went::Well(says);
    }

    /// What the sender says of the send under way.
    fn hear(&mut self) {
        if !matches!(self.went, Went::Sending | Went::Sent) {
            return;
        }
        let said = self
            .beside(".said")
            .and_then(|f| std::fs::read_to_string(f).ok())
            .unwrap_or_default();
        let said = said.trim_end().strip_prefix(&format!("{} ", self.kept.at)).unwrap_or("");
        let (word, why) = said.split_once(' ').unwrap_or((said, ""));
        let not = match word {
            "arrived" => return self.arrived("It arrived"),
            "queued" => return self.arrived("It arrived. It is working, so it reads this when it can"),
            "sent" if !self.kept.seen() => return self.arrived("Sent"),
            _ if now_ms().saturating_sub(self.kept.at) > LATE_MS => {
                "Cockpit can't see whether it was sent. Look at its screen. Your words are kept".into()
            }
            "sent" => {
                self.went = Went::Sent;
                return;
            }
            "unseen" => "Sent, but I can't see that it arrived. Look at its screen. Your words are kept".into(),
            "gone" => "It is gone. Your words are kept".into(),
            "asks" => "It waits for an answer. Your words are kept".into(),
            "typed" => "Something is typed there already. Your words are kept. esc, then Enter opens it".into(),
            "text" => "Your words are in its box, but nothing pressed Enter there. esc, then Enter opens it".into(),
            "no" => format!("Not sent: {why}. Your words are kept"),
            _ => return,
        };
        self.close();
        self.went = Went::Not(not);
    }

    /// The pane is gone, and with it the way back to its words, so tmux's paste list gets them.
    fn hand_over_gone(&mut self) {
        if self.kept.pane.is_empty() || self.gone.is_some() || matches!(self.went, Went::Sending | Went::Sent) {
            return;
        }
        self.gone = Some(String::new());
        self.went = Went::Not(format!("{} is gone", self.name));
        self.hand_over();
    }

    fn hand_over(&mut self) {
        let text = &self.kept.text;
        if self.gone.as_ref().is_none_or(|had| had == text) || text.trim().is_empty() {
            return;
        }
        self.went = Went::Not(match crate::data::tmux_keep(text, &self.kept.pane) {
            Ok(_) => {
                self.gone = Some(text.clone());
                format!("{} is gone. Your words are kept in tmux's paste list", self.name)
            }
            Err(e) => format!("{} is gone, and tmux took no copy of your words: {e}", self.name),
        });
    }

    /// The first words are for who runs in the pane now.
    fn begins(&mut self, p: Option<&Pane>) {
        if let Some(p) = p.filter(|_| self.kept.text.is_empty()) {
            self.kept.who = Who::of(p);
        }
    }

    /// `s` pasted into the box, for the agent `p`.
    pub fn paste(&mut self, s: &str, p: Option<&Pane>) {
        self.begins(p);
        let s = pasted(s, true);
        self.change(|text, cur| put(text, cur, &s));
    }

    fn change(&mut self, f: impl FnOnce(&mut String, &mut usize) -> usize) {
        let was = self.kept.text.clone();
        let left = f(&mut self.kept.text, &mut self.cur);
        if was != self.kept.text {
            self.unsaved = true;
            if matches!(self.went, Went::Well(_) | Went::Not(_)) && self.gone.is_none() {
                self.went = Went::None;
            }
        }
        if left > 0 {
            self.went = Went::Not(format!("The box is full: {left} characters were left out"));
        }
    }

    /// A key while a person writes to the agent `p`, none when it is gone, in a box `w` columns wide.
    pub fn key(&mut self, k: KeyEvent, p: Option<&Pane>, w: u16) -> Did {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let w = usize::from(w.saturating_sub(AROUND));
        self.begins(p);
        match k.code {
            KeyCode::F(1) => return Did::Pass,
            KeyCode::Esc => {
                self.leave();
                return Did::Leaves;
            }
            KeyCode::Tab | KeyCode::BackTab => {}
            KeyCode::Up | KeyCode::Down => self.cur = vertical(&self.kept.text, self.cur, w, k.code == KeyCode::Up),
            KeyCode::Enter if k.modifiers.is_empty() => return self.send(p),
            _ => self.change(|text, cur| edit(text, cur, k, ctrl, true)),
        }
        Did::Stays
    }

    fn send(&mut self, p: Option<&Pane>) -> Did {
        let under_way = matches!(self.went, Went::Sending | Went::Sent);
        let Some(p) = p.filter(|_| !under_way && !self.kept.text.trim().is_empty()) else {
            return Did::Stays;
        };
        let who = Who::of(p);
        if !self.kept.who.is(&who) {
            self.kept.who = who;
            self.unsaved = true;
            self.went = Went::Not("What runs there changed since you began to write. Enter sends it there".into());
            return Did::Asks;
        }
        self.kept.at = now_ms();
        self.kept.sent = self.kept.text.clone();
        self.went = match self.start_send() {
            Ok(()) => Went::Sending,
            Err(why) => {
                self.close();
                Went::Not(format!("Not sent: {why}. Your words are kept"))
            }
        };
        self.save();
        Did::Stays
    }

    fn start_send(&self) -> Result<(), String> {
        if crate::data::readonly() {
            return Err("COCKPIT_READONLY is set".into());
        }
        let file = self.file().ok_or("cockpit has no state folder to keep it in")?;
        write_own(&file, self.kept.line().as_bytes()).map_err(|e| format!("cockpit could not keep it first: {e}"))?;
        let quote = crate::msg::sh_quote;
        let cmd = format!(
            "COCKPIT_TUI_BIN={} \"${{TMUX_COCKPIT_DIR:?}}/scripts/cockpit-send\" {} {}",
            quote(&crate::poll::board()?),
            quote(file.to_str().ok_or("the state folder's name is not text")?),
            self.kept.at
        );
        Ok(crate::data::start_job(&cmd)?)
    }

    /// The rows the box asks for, `w` columns wide, over the agent `p`.
    pub fn rows(&self, w: u16, p: Option<&Pane>, th: &Theme) -> u16 {
        self.lines(usize::from(w.saturating_sub(AROUND)), p, th).len() as u16 + 2
    }

    fn says(&self, p: Option<&Pane>) -> (&str, bool) {
        match &self.went {
            Went::None if self.writes && p.is_some_and(|p| p.state == State::Running) => {
                ("It is working, so it reads this when it can", false)
            }
            Went::None => ("", false),
            Went::Sending => ("Sending", false),
            Went::Sent => ("Sent. Not seen by the agent yet", false),
            Went::Well(says) => (says, false),
            Went::Not(why) => (why, true),
        }
    }

    fn lines(&self, w: usize, p: Option<&Pane>, th: &Theme) -> Vec<Line<'static>> {
        let (dim, text) = (Style::new().fg(th.meta), Style::new().fg(th.value));
        let (says, bad) = self.says(p);
        let said = Style::new().fg(if bad { th.needs } else { th.meta });
        // why it was not sent always stands whole, and the words give way to it
        let says: Vec<Line> = match says {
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
    use crate::data::transcript::{Took, roots, took};
    let roots = roots(&crate::data::accounts::listed());
    let end = std::time::Instant::now() + ARRIVES;
    while std::time::Instant::now() < end {
        let opt = crate::data::tmux(&["show-option", "-pqv", "-t", pane, "@cockpit_transcript"]).unwrap_or_default();
        match took(&roots, opt.trim_end_matches('\n'), since / 1000, text.trim_end()) {
            Some(Took::Turn) => return 0,
            Some(Took::Queued) => return 1,
            None => std::thread::sleep(Duration::from_millis(250)),
        }
    }
    4
}
