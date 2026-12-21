//! The ask popup (#1506): `a` on a ▲ row whose pane has an open AskUserQuestion draws its
//! questions over the board, read-only. Picks stay in the popup and fill the check step; the
//! answer is given in the pane. The ask comes from the board's snapshot ([`crate::data::Pane::ask`]),
//! so the popup reads no transcript and starts no process.
use crate::ask::model::Ask;
use crate::chrome;
use crate::panel::view::many;
use crate::pick::{clean, clean_lines};
use crate::theme::{Glyphs, Theme};
use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

/// Narrower or shorter than this the options have no room.
const MIN_W: u16 = 40;
const MIN_H: u16 = 10;

pub struct Popup {
    pub ask: Ask,
    /// the question on screen; `ask.questions.len()` is the check step
    pub step: usize,
    /// the cursor in each question
    pub cur: Vec<usize>,
    /// the options picked in each question, ascending; none at open
    pub picks: Vec<Vec<usize>>,
    /// the `?` help's scroll offset while it is open
    pub help: Option<usize>,
}

/// What a key asks of the board.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Stay,
    Close,
    /// jump to the pane, as `↵` on its row does
    Jump,
}

/// A pick's mark before its option: a box for a multi-select question, a round one for the others.
fn mark(multi: bool, picked: bool) -> &'static str {
    match (multi, picked) {
        (true, false) => "[ ]",
        (true, true) => "[x]",
        (false, false) => "( )",
        (false, true) => "(x)",
    }
}

fn help_rows(g: &Glyphs) -> Vec<(String, String)> {
    let kv = |k: &str, v: &str| (crate::board::names(g, k), v.to_string());
    vec![
        kv("↑ ↓ j k", "move"),
        kv("space", "pick: a multi-select question toggles it, another replaces its pick"),
        kv("← → ⇥ ⇧⇥", "change question"),
        kv("c", "check: every question and its picks"),
        kv("1-9", "on the check, back to that question"),
        kv("↵", "jump to the pane"),
        kv("esc q", "close"),
        kv("?", "this help"),
    ]
}

impl Popup {
    /// The popup on `ask`'s first question, nothing picked.
    pub fn open(ask: Ask) -> Self {
        let n = ask.questions.len();
        Self {
            ask,
            step: 0,
            cur: vec![0; n],
            picks: vec![Vec::new(); n],
            help: None,
        }
    }

    /// Why the popup closes, now that its pane holds the ask `now`: none open is answered in the
    /// pane, one with another `use_id` replaced it. The same ask keeps it open.
    pub fn gone(&self, now: Option<&Ask>) -> Option<&'static str> {
        match now {
            None => Some("answered in the pane"),
            Some(a) if a.use_id != self.ask.use_id => Some("a newer ask replaced it"),
            Some(_) => None,
        }
    }

    /// A key over `area`. The help takes any key but a scroll key as its close.
    pub fn key(&mut self, th: &Theme, code: KeyCode, area: Rect) -> Step {
        if let Some(t) = self.help {
            let rows = (area.height as usize).saturating_sub(2);
            self.help = chrome::scroll(code, t, help_rows(&th.g).len().saturating_sub(rows), rows);
            return Step::Stay;
        }
        if matches!(code, KeyCode::Esc | KeyCode::Char('q')) || area.width < MIN_W || area.height < MIN_H {
            return Step::Close;
        }
        let n = self.ask.questions.len();
        let s = self.step;
        match code {
            KeyCode::Enter => return Step::Jump,
            KeyCode::Char('?') | KeyCode::F(1) => self.help = Some(0),
            KeyCode::Left | KeyCode::BackTab => self.step = s.saturating_sub(1),
            KeyCode::Right | KeyCode::Tab => self.step = (s + 1).min(n),
            KeyCode::Char('c') => self.step = n,
            KeyCode::Char(d @ '1'..='9') if s == n => {
                let q = d as usize - '1' as usize;
                if q < n {
                    self.step = q;
                }
            }
            KeyCode::Up | KeyCode::Char('k') if s < n => self.cur[s] = self.cur[s].saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') if s < n => {
                let last = self.ask.questions[s].options.len().saturating_sub(1);
                self.cur[s] = (self.cur[s] + 1).min(last);
            }
            KeyCode::Char(' ') if s < n => self.pick(s),
            _ => {}
        }
        Step::Stay
    }

    /// The cursor's option in question `s`: a multi-select question toggles it, another
    /// replaces its pick with it.
    fn pick(&mut self, s: usize) {
        let i = self.cur[s];
        let q = &self.ask.questions[s];
        if i >= q.options.len() {
            return;
        }
        let p = &mut self.picks[s];
        if !q.multi {
            *p = vec![i];
            return;
        }
        match p.binary_search(&i) {
            Ok(k) => {
                p.remove(k);
            }
            Err(k) => p.insert(k, i),
        }
    }

    /// The step line: each question's header, then the check, the one on screen marked by the
    /// selection glyph and reverse video, never colour alone.
    fn steps(&self, th: &Theme) -> Line<'static> {
        let names = self.ask.questions.iter().map(|q| clean(&q.header)).chain(["check".to_string()]);
        let mut spans = vec![];
        for (i, name) in names.enumerate() {
            let (cur, st) = if i == self.step {
                (th.g.active, Style::new().fg(th.accent).add_modifier(Modifier::REVERSED))
            } else {
                (" ", Style::new().fg(th.label))
            };
            if i > 0 {
                spans.push(Span::raw(" "));
            }
            spans.push(Span::styled(format!("{cur}{name}"), st));
        }
        Line::from(spans)
    }

    /// The question on screen, through the one question view, and the rows its cursor's option takes.
    fn question(&self, th: &Theme, w: usize) -> (Vec<Line<'static>>, std::ops::Range<usize>) {
        let (s, n) = (self.step, self.ask.questions.len());
        let q = &self.ask.questions[s];
        let rows: Vec<chrome::Row> = q
            .options
            .iter()
            .enumerate()
            .map(|(i, o)| chrome::Row {
                label: clean(&o.label),
                note: clean(&o.description),
                mark: mark(q.multi, self.picks[s].contains(&i)).to_string(),
            })
            .collect();
        let (mut lines, options) = chrome::question(th, &clean_lines(&q.text), (s + 1, n), &rows, self.cur[s], w, 0);
        let mut at = 0..0;
        for (i, o) in options.into_iter().enumerate() {
            if i == self.cur[s] {
                at = lines.len()..lines.len() + o.len();
            }
            lines.extend(o);
        }
        (lines, at)
    }

    /// The check step: every question, its digit first, with its picks or `— not answered`.
    fn check(&self, th: &Theme, w: usize) -> Vec<Line<'static>> {
        let mut out = vec![];
        for (i, (q, p)) in self.ask.questions.iter().zip(&self.picks).enumerate() {
            let (picked, st) = if p.is_empty() {
                (format!("{} not answered", th.g.dash), Style::new().fg(th.meta))
            } else {
                let labels: Vec<String> = p.iter().map(|&k| clean(&q.options[k].label)).collect();
                (labels.join(", "), Style::new().fg(th.value))
            };
            out.extend(many(&format!("{} {}: {picked}", i + 1, clean(&q.header)), w, "", st));
        }
        out
    }

    pub fn render(&self, f: &mut Frame, area: Rect, th: &Theme) {
        if area.width < MIN_W || area.height < MIN_H {
            chrome::floor(f, area, th, "ask", "make the window larger or rotate", "esc or q closes");
            return;
        }
        if let Some(top) = self.help {
            chrome::help(f, area, th, &help_rows(&th.g), top);
            return;
        }
        let [body, foot] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(area);
        let block = Block::new()
            .borders(Borders::ALL)
            .border_set(th.g.round)
            .border_style(Style::new().fg(th.label))
            .title(Line::from(Span::styled(" ask ", Style::new().fg(th.accent))));
        let inner = block.inner(body);
        let inner = Rect {
            x: inner.x + 1,
            width: inner.width.saturating_sub(2),
            ..inner
        };
        f.render_widget(Clear, area);
        f.render_widget(block, body);
        let [steps, _, rest] = Layout::vertical([Constraint::Length(1), Constraint::Length(1), Constraint::Min(0)]).areas(inner);
        f.render_widget(Paragraph::new(self.steps(th)), steps);
        let w = inner.width as usize;
        let (lines, at) = if self.step < self.ask.questions.len() {
            self.question(th, w)
        } else {
            (self.check(th, w), 0..0)
        };
        // the cursor's option stays on screen
        let top = at.end.saturating_sub(rest.height as usize).min(at.start);
        f.render_widget(Paragraph::new(lines.into_iter().skip(top).collect::<Vec<_>>()), rest);
        let g = &th.g;
        let say = format!("read-only {} answer in the pane {} {} jump", g.dot, g.dot, g.key_enter);
        let say = format!(" {}", g.trunc(&say, (area.width as usize).saturating_sub(1)));
        f.render_widget(Paragraph::new(Line::from(Span::styled(say, Style::new().fg(th.value)))), foot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ask::model::{Choice, Question};

    fn ask(id: &str, multi: &[bool]) -> Ask {
        Ask {
            use_id: id.into(),
            questions: multi
                .iter()
                .enumerate()
                .map(|(k, &multi)| Question {
                    text: format!("Question {k}?"),
                    header: format!("H{k}"),
                    multi,
                    options: (0..3)
                        .map(|i| Choice {
                            label: format!("o{i}"),
                            description: String::new(),
                            preview: None,
                        })
                        .collect(),
                })
                .collect(),
        }
    }

    /// #1506: a new snapshot with no open ask closes the popup as answered in the pane, one with
    /// another `use_id` as replaced, and the same ask keeps it open.
    #[test]
    fn the_popup_closes_when_the_ask_is_answered_or_replaced() {
        let p = Popup::open(ask("toolu_1", &[false]));
        assert_eq!(p.gone(None), Some("answered in the pane"));
        assert_eq!(p.gone(Some(&ask("toolu_2", &[false]))), Some("a newer ask replaced it"));
        assert_eq!(p.gone(Some(&ask("toolu_1", &[false]))), None);
    }

    /// #1506: space on a multi-select question toggles the cursor's option, picks kept in
    /// order; on a single-select one it replaces the pick.
    #[test]
    fn multi_select_toggles_and_single_select_replaces() {
        let (th, area) = (Theme::no_color(), Rect::new(0, 0, 80, 24));
        let mut p = Popup::open(ask("u", &[true, false]));
        for k in [
            KeyCode::Down,
            KeyCode::Down,
            KeyCode::Char(' '),
            KeyCode::Up,
            KeyCode::Up,
            KeyCode::Char(' '),
        ] {
            p.key(&th, k, area);
        }
        assert_eq!(p.picks[0], [0, 2], "two picks, ascending");
        p.key(&th, KeyCode::Char(' '), area);
        assert_eq!(p.picks[0], [2], "a second space takes it back");
        p.key(&th, KeyCode::Tab, area);
        for k in [KeyCode::Char(' '), KeyCode::Down, KeyCode::Char(' ')] {
            p.key(&th, k, area);
        }
        assert_eq!(p.picks[1], [1], "the second pick replaced the first");
    }
}
