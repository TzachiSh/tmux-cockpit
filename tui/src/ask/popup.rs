//! The ask popup (#1506): `a` on a ▲ row whose pane has an open AskUserQuestion draws its
//! questions over the board, read-only. Picks stay in the popup and fill the check step; the
//! answer is given in the pane. The ask comes from the board's snapshot ([`crate::data::Pane::ask`]),
//! so the popup reads no transcript and starts no process.
use crate::ask::model::Ask;
use crate::ask::rules::ActionKind;
use crate::ask::tags::{self, Action, Risk, Tags};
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
use std::ops::Range;
use unicode_width::UnicodeWidthStr;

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
    /// each question's first line on screen, then the check step's; 0 at open
    pub top: Vec<usize>,
}

/// The popup laid out for an area, by [`Popup::lay`] for its keys and its draw alike: the box,
/// the text inside it, the step line's rows, the step's lines (a question's head and options,
/// or the check), each option's lines among them, the rows they get under the step line, and
/// the first line shown.
struct Laid {
    frame: Rect,
    foot: Rect,
    inner: Rect,
    steps: Vec<Line<'static>>,
    lines: Vec<Line<'static>>,
    options: Vec<Range<usize>>,
    rows: usize,
    /// the first line on screen: the stored top within the lines, moved only when none of the
    /// cursor's lines is in view (see [`Popup::lay`]), as after a resize
    top: usize,
}

/// The first line on screen that brings option `r` into view from `top`: its start when it
/// is above, or below and taller than `rows`; its end at the bottom when it is below and fits.
fn shown(top: usize, r: &Range<usize>, rows: usize) -> usize {
    if r.start < top {
        r.start
    } else if r.end > top + rows {
        if r.len() <= rows { r.end - rows } else { r.start }
    } else {
        top
    }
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

/// `text` without its last copy of `group`, a qty group `tags::option_tags` left after the rest
/// of the text, and the spaces before it.
fn without(text: &str, group: &str) -> String {
    match text.rfind(group) {
        Some(at) => format!("{}{}", text[..at].trim_end_matches(' '), &text[at + group.len()..]),
        None => text.to_string(),
    }
}

/// What [`tag_words`] gives a row: its badge, its sets of meta parts and its bar line's parts.
type Words = (Option<String>, Vec<Vec<Span<'static>>>, Vec<Span<'static>>);

/// An option's tags as the popup shows them (#1505): the badge after its label, then the sets of
/// parts under its description, each on lines of its own: the risk and the undo first, then the
/// agent's reason, a line break in it a space. The star goes only on an option the agent did not
/// tag `risk: high` or `undo: no`, and whose `text` holds no `[risk:` or `[undo:`, in any
/// case, the parse left there; a starred option with no risk tag says so. `risk: high` takes the
/// warning colour. When the question's quantities compare (`eighths` is this option's bar from
/// [`tags::bars`]), the bar line's parts follow: the qty's name, the bar in the label's colour,
/// one for every option, and the number and unit as the tag wrote them. The bar takes no accent,
/// since the accent marks the agent's advice and the longest bar may be on the riskiest option.
/// Every word the popup shows for a tag is here.
fn tag_words(th: &Theme, t: &Tags, text: &str, eighths: Option<u16>) -> Words {
    let dim = Style::new().fg(th.meta);
    let low = text.to_ascii_lowercase();
    let unread = low.contains("[risk:") || low.contains("[undo:");
    let starred = t.rec.is_some() && !unread && t.risk != Some(Risk::High) && t.undo != Some(false);
    let badge = starred.then(|| format!("{} recommended", th.g.star));
    let mut risk = vec![];
    match t.risk {
        Some(r) => {
            let (word, fg) = match r {
                Risk::Low => ("low", th.meta),
                Risk::Medium => ("medium", th.meta),
                Risk::High => ("high", th.needs),
            };
            risk.push(Span::styled(format!("risk: {word}"), Style::new().fg(fg)));
        }
        None if starred => risk.push(Span::styled("risk not given", dim)),
        None => {}
    }
    if let Some(yes) = t.undo {
        risk.push(Span::styled(if yes { "can be undone" } else { "can't be undone" }, dim));
    }
    let mut meta = vec![];
    if !risk.is_empty() {
        meta.push(risk);
    }
    if let Some(why) = &t.rec {
        let why = clean(&why.replace('\n', " "));
        meta.push(vec![Span::styled(format!("agent suggests: {why}"), dim)]);
    }
    let mut bar = vec![];
    if let (Some(q), Some(n)) = (&t.qty, eighths) {
        let (e, n) = (&th.g.eighths, usize::from(n));
        bar.push(Span::styled(q.name.clone(), dim));
        let cells = format!("{}{}", e[8].repeat(n / 8), e[n % 8]);
        // a 0, or under a whole cell in the ascii tier, draws no bar, and the number follows the name
        if !cells.is_empty() {
            bar.push(Span::styled(cells, Style::new().fg(th.value)));
        }
        bar.push(Span::styled(format!("{}{}", q.text, q.unit), dim));
    }
    (badge, meta, bar)
}

/// The line under a question whose options carry tags the popup shows (#1505), or whose text
/// ends in an action tag (#1506): the agent wrote them, and nothing checks them.
const TAGS_NOTE: &str = "tags are the agent's own, not checked";

/// The line a question's action tag gets under its text (#1506): what the agent says is asked,
/// in the tag's own values. It claims nothing the cockpit checked.
fn action_words(a: &Action) -> String {
    // the parse gives merge and cleanup-lane exactly one key, continue-queue none
    let what = match a.kind {
        ActionKind::Merge => format!("merge PR {}", a.args[0].1),
        ActionKind::CleanupLane => format!("clean up lane {}", a.args[0].1),
        ActionKind::ContinueQueue => "continue the queue".to_string(),
    };
    format!("agent says this is: {what}")
}

/// The rows a focused option's preview may take (#2665): half of the `rows` under the step line,
/// at least 2 and at most 12, so a long one costs few key presses and the cursor's neighbours
/// stay in view.
fn cap(rows: usize) -> usize {
    (rows / 2).clamp(2, 12)
}

/// The focused option's preview (#2665): [`clean_lines`], then at most `most` lines cut to the
/// room by [`chrome::cut`], each `pad` columns in, at the description's column, after a gutter,
/// then [`chrome::more`] for the lines left out. Never wrapped: a preview is often code or a
/// drawn layout, whose columns are its meaning.
fn preview(th: &Theme, text: &str, pad: usize, w: usize, most: usize) -> Vec<Line<'static>> {
    let text = clean_lines(text);
    let gutter = format!("{} ", th.g.plain.vertical_left);
    let room = w.saturating_sub(pad + gutter.width());
    let lead = " ".repeat(pad);
    let mut out: Vec<Line<'static>> = chrome::cut(th, &text, room, most, Style::new().fg(th.value))
        .into_iter()
        .map(|l| {
            let mut spans = vec![Span::raw(lead.clone()), Span::styled(gutter.clone(), Style::new().fg(th.faint))];
            spans.extend(l.spans);
            Line::from(spans).style(l.style)
        })
        .collect();
    let left = text.lines().count().saturating_sub(most);
    if left > 0 {
        let mut l = chrome::more(th, left);
        l.spans.insert(0, Span::raw(lead));
        out.push(l);
    }
    out
}

fn help_rows(g: &Glyphs) -> Vec<(String, String)> {
    let kv = |k: &str, v: &str| (crate::board::names(g, k), v.to_string());
    vec![
        kv("↑ ↓ j k", "move, and scroll a long option"),
        kv("space", "pick: a multi-select toggles, others replace the pick"),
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
            top: vec![0; n + 1],
        }
    }

    /// Why the popup closes, now that its pane holds the ask `now`: none open is no longer open,
    /// whether answered, dismissed or its pane gone; one with another `use_id` replaced it. The
    /// same ask keeps it open.
    pub fn gone(&self, now: Option<&Ask>) -> Option<&'static str> {
        match now {
            None => Some("the question is no longer open"),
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
            KeyCode::Up | KeyCode::Char('k') => self.mv(th, area, true),
            KeyCode::Down | KeyCode::Char('j') => self.mv(th, area, false),
            KeyCode::Char(' ') if s < n => self.pick(s),
            _ => {}
        }
        Step::Stay
    }

    /// ↑ (`up`) or ↓ over `area`. On a question: a line within the cursor's option while it runs
    /// past the view, else the cursor to the next option, brought into view; ↑ on the first
    /// option scrolls on up to the question's head. On the check step: a line.
    fn mv(&mut self, th: &Theme, area: Rect, up: bool) {
        let b = self.lay(th, area);
        let s = self.step;
        let t = b.top;
        let t = if s == self.ask.questions.len() {
            if up { t.saturating_sub(1) } else { t + 1 }
        } else {
            let c = self.cur[s];
            // with no options the head is all there is to read
            let at = b.options.get(c).cloned().unwrap_or(0..b.lines.len());
            if up && at.start < t {
                t - 1
            } else if !up && at.end > t + b.rows {
                t + 1
            } else if up && c == 0 {
                t.saturating_sub(1)
            } else {
                let next = if up { c - 1 } else { c + 1 };
                if next < b.options.len() {
                    self.top[s] = t;
                    self.cur[s] = next;
                    // the option as it draws with the cursor on it: only then does its preview
                    // show, and the one left behind folds, which can leave t past the last top
                    // the lines allow, so the move starts from the top that lay draws (#2665)
                    let moved = self.lay(th, area);
                    shown(moved.top, &moved.options[next], moved.rows)
                } else {
                    t
                }
            }
        };
        self.top[s] = t;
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
    /// selection glyph and reverse video, never colour alone. It wraps between steps at `w`, and a
    /// step wider than `w` is cut at its end, so its mark stays.
    fn steps(&self, th: &Theme, w: usize) -> Vec<Line<'static>> {
        let names = self.ask.questions.iter().map(|q| clean(&q.header)).chain(["check".to_string()]);
        let (mut out, mut spans, mut used) = (vec![], vec![], 0);
        for (i, name) in names.enumerate() {
            let (cur, st) = if i == self.step {
                (th.g.active, Style::new().fg(th.accent).add_modifier(Modifier::REVERSED))
            } else {
                (" ", Style::new().fg(th.label))
            };
            let step = th.g.trunc(&format!("{cur}{name}"), w);
            if !spans.is_empty() && used + 1 + step.width() > w {
                out.push(Line::from(std::mem::take(&mut spans)));
                used = 0;
            }
            if !spans.is_empty() {
                spans.push(Span::raw(" "));
                used += 1;
            }
            used += step.width();
            spans.push(Span::styled(step, st));
        }
        out.push(Line::from(spans));
        out
    }

    /// The question on screen, through the one question view, and the lines each option takes,
    /// the cursor's with its preview under it, capped for `room` rows on screen (#2665).
    fn question(&self, th: &Theme, w: usize, room: usize) -> (Vec<Line<'static>>, Vec<Range<usize>>) {
        let (s, n) = (self.step, self.ask.questions.len());
        let q = &self.ask.questions[s];
        let parsed: Vec<(String, Tags)> = q.options.iter().map(|o| tags::option_tags(&o.description)).collect();
        let qtys: Vec<Option<&tags::Qty>> = parsed.iter().map(|(_, t)| t.qty.as_ref()).collect();
        let bars = tags::bars(&qtys);
        // the largest bar's width, so every option's bar starts at one column
        let full = th.g.eighths[8].width() * usize::from(tags::BAR_MAX / 8);
        let rows: Vec<chrome::Row> = q
            .options
            .iter()
            .zip(&parsed)
            .enumerate()
            .map(|(i, (o, (text, t)))| {
                let drawn = bars.as_ref().map(|b| b[i]);
                let (badge, meta, bar) = tag_words(th, t, text, drawn);
                // a qty leaves the text only where its bar takes its place
                let note = match (&t.qty, drawn) {
                    (Some(q), Some(_)) => without(text, &q.group),
                    _ => text.clone(),
                };
                chrome::Row {
                    label: clean(&o.label),
                    note: clean_lines(&note),
                    mark: mark(q.multi, self.picks[s].contains(&i)).to_string(),
                    badge,
                    meta,
                    bar,
                    bar_full: if drawn.is_some() { full } else { 0 },
                }
            })
            .collect();
        let (text, act) = tags::question_action(&q.text);
        let (mut lines, options) = chrome::question(th, &clean_lines(&text), (s + 1, n), &rows, self.cur[s], w, 0);
        // under the question's text, before the blank line that ends the head: the note when
        // anything the agent tagged is shown, then the action line
        let dim = Style::new().fg(th.meta);
        let mut under = vec![];
        if act.is_some() || rows.iter().any(|r| !r.meta.is_empty() || !r.bar.is_empty()) {
            under.extend(many(TAGS_NOTE, w, "", dim));
        }
        if let Some(a) = &act {
            under.extend(many(&action_words(a), w, "", dim));
        }
        let at = lines.len() - 1;
        lines.splice(at..at, under);
        let mut at = vec![];
        for (i, mut o) in options.into_iter().enumerate() {
            if i == self.cur[s]
                && let Some(p) = &q.options[i].preview
            {
                let pad = chrome::lead(th, true, i + 1, &format!("{} ", rows[i].mark)).width();
                o.extend(preview(th, p, pad, w, cap(room)));
            }
            at.push(lines.len()..lines.len() + o.len());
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

    /// The popup over `area`, as both [`Popup::key`] and [`Popup::render`] see it.
    fn lay(&self, th: &Theme, area: Rect) -> Laid {
        let [frame, foot] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(area);
        let inner = Block::new().borders(Borders::ALL).inner(frame);
        let inner = Rect {
            x: inner.x + 1,
            width: inner.width.saturating_sub(2),
            ..inner
        };
        let w = inner.width as usize;
        let steps = self.steps(th, w);
        // the step line, then a blank one
        let rows = (inner.height as usize).saturating_sub(steps.len() + 1);
        let (lines, options) = if self.step < self.ask.questions.len() {
            self.question(th, w, rows)
        } else {
            (self.check(th, w), vec![])
        };
        let top = self.top[self.step].min(lines.len().saturating_sub(rows));
        // The top stays while the cursor's lines have one in view, else it moves the least way
        // to bring its option in. The cursor's lines are its option's, and the first option's
        // start at the head, since the head is read on the way to it. So a tall option read
        // mid-way stays put, and a head taller than the view is read from its first line.
        let top = match self.cur.get(self.step).map(|&c| (c, options.get(c))) {
            Some((c, Some(r))) => {
                let from = if c == 0 { 0 } else { r.start };
                if r.end <= top || from >= top + rows {
                    shown(top, r, rows)
                } else {
                    top
                }
            }
            _ => top,
        };
        Laid {
            frame,
            foot,
            inner,
            steps,
            lines,
            options,
            rows,
            top,
        }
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
        let b = self.lay(th, area);
        let block = Block::new()
            .borders(Borders::ALL)
            .border_set(th.g.round)
            .border_style(Style::new().fg(th.label))
            .title(Line::from(Span::styled(" ask ", Style::new().fg(th.accent))));
        f.render_widget(Clear, area);
        f.render_widget(block, b.frame);
        let n = b.steps.len() as u16;
        let [steps, _, rest] = Layout::vertical([Constraint::Length(n), Constraint::Length(1), Constraint::Min(0)]).areas(b.inner);
        f.render_widget(Paragraph::new(b.steps), steps);
        f.render_widget(Paragraph::new(b.lines.into_iter().skip(b.top).collect::<Vec<_>>()), rest);
        let g = &th.g;
        let say = format!("read-only {} answer in the pane {} {} jump", g.dot, g.dot, g.key_enter);
        let say = format!(" {}", g.trunc(&say, (area.width as usize).saturating_sub(1)));
        f.render_widget(Paragraph::new(Line::from(Span::styled(say, Style::new().fg(th.value)))), b.foot);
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

    /// #1506: a new snapshot with no open ask closes the popup as no longer open, one with
    /// another `use_id` as replaced, and the same ask keeps it open.
    #[test]
    fn the_popup_closes_when_the_ask_is_answered_or_replaced() {
        let p = Popup::open(ask("toolu_1", &[false]));
        assert_eq!(p.gone(None), Some("the question is no longer open"));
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
