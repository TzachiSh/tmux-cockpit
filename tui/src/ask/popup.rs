//! The question window (#1506, #3238): `a` on a `!` row whose pane has an open AskUserQuestion shows its questions
//! in place of the board, and takes the answer while a hook waits for it (`give.rs`, #1507). Else the pane does, which
//! Enter opens. A question that fits stands in the box beside the agent's screen instead ([`Popup::boxed`]). A finished plan
//! (#3467) has the same window: the plan scrolls, and the answers stay in sight under it.
use crate::ask::answer::Open;
use crate::ask::give::{Enters, Given, Went};
use crate::ask::model::Ask;
use crate::ask::rules::ActionKind;
use crate::ask::tags::{self, Action, Risk, Tags};
use crate::board::both::Both;
use crate::chrome;
use crate::panel::view::{cursor_style, many, typed};
use crate::pick::{clean, clean_lines};
use crate::theme::{Glyphs, Theme};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use serde_json::{Map, Value};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::path::PathBuf;
use unicode_width::UnicodeWidthStr;

/// Narrower or shorter than this the options have no room.
const MIN_W: u16 = 40;
const MIN_H: u16 = 10;
/// The most rows that own words take in the box, those the box says under them counted.
const OWN: usize = 3;
/// The place of a cursor that is on no answer, as it is when a plan opens: an Enter by habit gives no yes.
pub(super) const UNLIT: usize = usize::MAX;

#[derive(Clone, Debug, PartialEq)]
pub struct Popup {
    pub ask: Ask,
    /// the pane of the agent that asks
    pub pane: String,
    /// the name of the agent that asks
    pub(super) who: String,
    /// the transcript the ask stands in
    pub(super) at: Option<PathBuf>,
    /// the file of what was typed and picked
    pub(super) both: Both,
    /// a person is at it. Else it only shows in the box
    pub on: bool,
    /// whether a hook waits for the answer
    pub(super) open: Open,
    pub(super) given: Given,
    /// the cursor in the own words of the question on screen
    pub(super) caret: usize,
    pub(super) went: Went,
    /// the question ended while a person was at it, and how
    pub(super) ended: Option<String>,
    /// the answers as they were sent
    pub(super) sent: Option<Map<String, Value>>,
    /// the options picked for each question as they were sent, as another board can still change `given`
    pub(super) sent_picks: Vec<Vec<usize>>,
    /// the question on screen
    pub step: usize,
    /// the cursor in each question
    pub cur: Vec<usize>,
    /// the first line of the question's risks while `F2` shows them
    pub risks: Option<usize>,
    /// the help's scroll offset, of `F1`, while it is open
    pub help: Option<usize>,
    /// each question's first line on screen; 0 at open
    pub top: Vec<usize>,
}

/// What the row for own words asks for at a plan.
const OWN_NO: &str = "Type what to change";

/// The window laid out for an area, by [`Popup::lay`] for its keys and its draw alike.
struct Laid {
    inner: Rect,
    /// the questions' names, each a tab. None for one question.
    tabs: Vec<Line<'static>>,
    /// where each name stands in `inner`
    names: Vec<Rect>,
    /// the question's head and its options, or its risks. The first column of each is the margin.
    lines: Vec<Line<'static>>,
    options: Vec<Opt>,
    /// what the last rows say: of the options below them, where one of them has a warning, and how the answer went
    below: Vec<Line<'static>>,
    /// which of these rows is of which answer
    taps: Vec<(usize, usize)>,
    /// the rows the lines get under the tabs
    rows: usize,
    /// the first line on screen: the stored top within the lines, moved only when none of the
    /// cursor's lines is in view (see [`Popup::lay`]), as after a resize
    top: usize,
}

/// An option of the question on screen.
struct Opt {
    /// its lines among the question's
    at: Range<usize>,
    /// how many of them are its name and its warning
    head: usize,
    tags: Tags,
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
    /// open the pane, as `Enter` on its row does
    Jump,
    /// a number or a letter: the next Enter is meant for it
    Chose,
    /// an answer was taken, and an Enter held down is not one for the next question
    Next,
}

/// `text` without its last copy of `group`, a qty group `tags::option_tags` left after the rest
/// of the text, and the spaces before it.
fn without(text: &str, group: &str) -> String {
    match text.rfind(group) {
        Some(at) => format!("{}{}", text[..at].trim_end_matches(' '), &text[at + group.len()..]),
        None => text.to_string(),
    }
}

/// Whether `text`, what the parse left of a description, holds a risk or undo tag that it could not read.
fn unread(text: &str) -> bool {
    let low = text.to_ascii_lowercase();
    low.contains("[risk:") || low.contains("[undo:")
}

/// Whether an option gets "Recommended" (#1505): not one the agent tagged `risk: high` or `undo: no`, and not one
/// with such a tag [`unread`].
fn recommended(t: &Tags, text: &str) -> bool {
    t.rec.is_some() && !unread(text) && t.risk != Some(Risk::High) && t.undo != Some(false)
}

/// What always shows of an option, and of those below the last row on screen: a high risk, and that it can't be
/// undone. None where no one of `tags` says either.
fn warning(th: &Theme, tags: &[&Tags]) -> Option<Span<'static>> {
    let high = tags.iter().any(|t| t.risk == Some(Risk::High)).then_some("high risk");
    let undo = tags.iter().any(|t| t.undo == Some(false)).then_some("can't be undone");
    let words: Vec<&str> = high.into_iter().chain(undo).collect();
    let says = words.join(&format!(" {} ", th.g.dot));
    (!words.is_empty()).then(|| Span::styled(format!("{} {says}", th.g.warn), Style::new().fg(th.error)))
}

/// An option's bar line: the qty's name, the bar in the label's colour, one for every option, and the number and unit
/// as the tag wrote them. A number with no unit counts the name, and stands before it. `eighths` is its bar from
/// [`tags::bars`], `None` where the question's quantities do not compare: the line has no bar then.
/// The bar takes no accent, since the longest bar may be on the riskiest option.
fn bar(th: &Theme, t: &Tags, eighths: Option<u16>) -> Vec<Span<'static>> {
    let Some(q) = &t.qty else { return vec![] };
    let dim = Style::new().fg(th.meta);
    if q.unit.is_empty() {
        return vec![Span::styled(format!("{} {}", q.text, q.name), dim)];
    }
    let mut out = vec![Span::styled(q.name.clone(), dim)];
    let (e, n) = (&th.g.eighths, usize::from(eighths.unwrap_or(0)));
    let cells = format!("{}{}", e[8].repeat(n / 8), e[n % 8]);
    // a 0, or under a whole cell in the ascii tier, draws no bar, and the number follows the name
    if !cells.is_empty() {
        out.push(Span::styled(cells, Style::new().fg(th.value)));
    }
    out.push(Span::styled(format!("{}{}", q.text, q.unit), dim));
    out
}

/// What a question's action tag (#1506) says is asked, in the tag's own values. It claims nothing the cockpit
/// checked.
fn action_words(a: &Action) -> String {
    // the parse gives merge and cleanup-lane exactly one key, continue-queue none
    let what = match a.kind {
        ActionKind::Merge => format!("merge PR {}", a.args[0].1),
        ActionKind::CleanupLane => format!("clean up lane {}", a.args[0].1),
        ActionKind::ContinueQueue => "continue the queue".to_string(),
    };
    format!("The agent says this is: {what}")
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

impl Popup {
    /// The window on the first question of `ask`, which the agent `who` asks in `pane`. `at`: the transcript it stands in,
    /// `file`: where what is typed for it is kept.
    pub fn open(ask: Ask, pane: &str, who: &str, at: Option<PathBuf>, file: Option<PathBuf>) -> Self {
        let n = ask.questions.len();
        // an Enter by habit, or the second of two, answers nothing
        let cur = vec![UNLIT; n];
        let mut p = Self {
            given: Given::of(&ask, &clean(who), at.as_deref()),
            ask,
            pane: pane.into(),
            who: clean(who),
            at,
            both: Both::at(file),
            on: false,
            open: Open::No,
            caret: 0,
            went: Went::None,
            ended: None,
            sent: None,
            sent_picks: vec![],
            step: 0,
            cur,
            risks: None,
            help: None,
            top: vec![0; n],
        };
        p.load();
        p.look();
        p
    }

    /// The columns own words get in the window over `area`.
    fn own_w(area: Rect) -> usize {
        usize::from(chrome::room(area).body.width).saturating_sub(1)
    }

    /// A key over `area`, or in the box, whose own words have `boxed` columns. The help takes any key but a scroll key as
    /// its close. A letter is text or nothing, never a command: a person who types does not see in time that the question
    /// closed, and the letters after it would be keys of the board.
    pub fn key(&mut self, th: &Theme, k: KeyEvent, area: Rect, boxed: Option<usize>) -> Step {
        let code = k.code;
        if let Some(t) = self.help {
            self.help = chrome::help_scroll(code, t, &self.help_rows(&th.g), area);
            return Step::Stay;
        }
        let small = chrome::too_small(area, (MIN_W, MIN_H));
        if self.risks.is_some() && !small && matches!(code, KeyCode::Esc | KeyCode::F(2)) {
            self.risks = None;
            return Step::Stay;
        }
        if code == KeyCode::Esc {
            return Step::Close;
        }
        if small {
            return Step::Stay;
        }
        // one with a modifier is a new line in the words, or nothing
        let enters = match self.enters() {
            _ if code != KeyCode::Enter => None,
            Enters::Line => Some(Enters::Line),
            does => k.modifiers.is_empty().then_some(does),
        };
        match enters {
            Some(Enters::Nothing) => return Step::Stay,
            Some(Enters::Back) => return Step::Close,
            Some(Enters::Opens) => return Step::Jump,
            Some(Enters::Line | Enters::Gives) | None => {}
        }
        if self.ask.plan && matches!(code, KeyCode::PageUp | KeyCode::PageDown) {
            let page = self.lay(th, area).rows.saturating_sub(1).max(1);
            self.scroll(th, area, code == KeyCode::PageUp, page);
            return Step::Stay;
        }
        if self.writes() && self.risks.is_none() {
            let was = (self.step, self.row(), self.given.own[self.step].len());
            let step = match enters {
                Some(Enters::Line) => Some(self.line()),
                Some(_) => Some(self.enter()),
                None => self.give(k, boxed.unwrap_or_else(|| Self::own_w(area))),
            };
            if let Some(step) = step {
                if boxed.is_none()
                    && !self.ask.plan
                    && was.0 == self.step
                    && was != (self.step, self.row(), self.given.own[self.step].len())
                {
                    let top = self.top[self.step];
                    self.light(th, area, self.row(), top);
                }
                return step;
            }
        }
        match code {
            KeyCode::F(1) => self.help = Some(0),
            KeyCode::F(2) if !self.ask.plan => self.risks = Some(0),
            KeyCode::Left | KeyCode::BackTab => self.go(self.step.saturating_sub(1)),
            KeyCode::Right | KeyCode::Tab => self.go((self.step + 1).min(self.ask.questions.len().saturating_sub(1))),
            KeyCode::Up | KeyCode::Down if boxed.is_some() => {
                let to = match self.row() {
                    UNLIT => 0,
                    c if code == KeyCode::Up => c.saturating_sub(1),
                    c => c + 1,
                };
                self.light_row(to.min(self.rows().saturating_sub(1)));
            }
            KeyCode::Up | KeyCode::Down if self.ask.plan => self.scroll(th, area, code == KeyCode::Up, 1),
            KeyCode::Up => self.mv(th, area, true),
            KeyCode::Down => self.mv(th, area, false),
            _ => {}
        }
        Step::Stay
    }

    /// Whether a plan is on screen, for the wheel.
    pub fn scrolls(&self) -> bool {
        self.ask.plan && self.help.is_none()
    }

    /// Moves the plan `by` lines over `area`.
    pub fn scroll(&mut self, th: &Theme, area: Rect, up: bool, by: usize) {
        let top = self.lay(th, area).top;
        self.top[0] = if up { top.saturating_sub(by) } else { top + by };
    }

    fn light_row(&mut self, i: usize) {
        self.point(i);
        self.caret = self.given.own[self.step].len();
    }

    /// Shows question `step`.
    pub(super) fn go(&mut self, step: usize) {
        if std::mem::replace(&mut self.step, step) != step {
            self.risks = self.risks.map(|_| 0);
            self.caret = self.given.own[step].len();
            if !self.sent() {
                self.went = Went::None;
            }
        }
    }

    /// A tap on part `i` over `area`, or in the box, the tabs counted before the answers, as [`Popup::render`] adds them. One
    /// on a tab shows its question. One on an answer moves the cursor there, and on the answer that has it does what Enter
    /// does. Where several may be chosen it picks.
    pub fn tap(&mut self, th: &Theme, i: usize, area: Rect, boxed: bool) -> Step {
        let q = &self.ask.questions[self.step];
        let (options, multi) = (q.options.len(), q.multi);
        let tabs = if self.ask.questions.len() > 1 {
            self.ask.questions.len()
        } else {
            0
        };
        let Some(option) = i.checked_sub(tabs) else {
            self.go(i);
            return Step::Stay;
        };
        if self.sending() || self.ended.is_some() || option >= self.rows() {
            return Step::Stay;
        }
        let there = option == self.row();
        if there && !self.takes() {
            return match self.enters() {
                Enters::Opens => Step::Jump,
                _ => Step::Stay,
            };
        }
        if boxed || self.ask.plan {
            self.light_row(option);
        } else if !there {
            let top = self.lay(th, area).top;
            self.light(th, area, option, top);
        }
        if self.takes() && multi && option < options {
            self.pick(option);
        } else if there {
            return self.enter();
        }
        Step::Stay
    }

    /// Moves the cursor to option `next`, and the first line on screen from `top` as far as brings it into view.
    fn light(&mut self, th: &Theme, area: Rect, next: usize, top: usize) {
        let s = self.step;
        self.top[s] = top;
        if next != self.row() {
            self.light_row(next);
        }
        // the option as it draws with the cursor on it: only then does its preview
        // show, and the one left behind folds, which can leave top past the last one
        // the lines allow, so the move starts from the top that lay draws (#2665)
        let moved = self.lay(th, area);
        // a question without options has no row
        if let Some(o) = moved.options.get(next) {
            self.top[s] = shown(moved.top, &o.at, moved.rows);
        }
    }

    /// ↑ (`up`) or ↓ over `area`. On a question: a line within the cursor's option while it runs
    /// past the view, else the cursor to the next option, brought into view; ↑ on the first
    /// option scrolls on up to the question's head. With none lit it comes to the first once the question is read. In the
    /// risks: a line.
    fn mv(&mut self, th: &Theme, area: Rect, up: bool) {
        let b = self.lay(th, area);
        let s = self.step;
        let t = b.top;
        if self.risks.is_some() {
            self.risks = Some(if up { t.saturating_sub(1) } else { t + 1 });
            return;
        }
        let c = self.row();
        // with no options the head is all there is to read
        let head = || 0..b.options.first().map_or(b.lines.len(), |o| o.at.start);
        let at = b.options.get(c).map(|o| o.at.clone()).unwrap_or_else(head);
        self.top[s] = if up && at.start < t {
            t - 1
        } else if !up && at.end > t + b.rows {
            t + 1
        } else if up && c == 0 {
            t.saturating_sub(1)
        } else {
            let next = match c {
                UNLIT => 0,
                _ if up => c - 1,
                _ => c + 1,
            };
            if next < b.options.len() {
                return self.light(th, area, next, t);
            }
            t
        };
    }

    /// The questions' names, the one on screen lit, and where each stands in `inner`. They wrap between names at its
    /// width, and one wider than that is cut.
    fn tabs(&self, th: &Theme, inner: Rect) -> (Vec<Line<'static>>, Vec<Rect>) {
        if self.ask.questions.len() < 2 {
            return (vec![], vec![]);
        }
        const APART: usize = 3;
        let w = usize::from(inner.width);
        let (mut out, mut spans, mut used, mut names) = (vec![], vec![], 0, vec![]);
        for (i, q) in self.ask.questions.iter().enumerate() {
            let given = if self.given.chosen[i].is_some() {
                format!("{} ", th.g.done)
            } else {
                String::new()
            };
            let name = th.g.trunc(&(given + &clean(&q.header)), w);
            if !spans.is_empty() && used + APART + name.width() > w {
                out.push(Line::from(std::mem::take(&mut spans)));
                used = 0;
            }
            if !spans.is_empty() {
                spans.push(Span::raw(" ".repeat(APART)));
                used += APART;
            }
            let at = Rect::new(inner.x + used as u16, inner.y + out.len() as u16, name.width() as u16, 1);
            names.push(at.intersection(inner));
            used += name.width();
            let st = if i == self.step {
                chrome::name(th, true)
            } else {
                Style::new().fg(th.meta)
            };
            spans.push(Span::styled(name, st));
        }
        out.push(Line::from(spans));
        (out, names)
    }

    /// The question on screen, through the one question view, and the lines each option takes,
    /// the cursor's with its preview under it, capped for `room` rows on screen (#2665), and the row for own words as the
    /// last. The mark of the lit one stands in the margin, the first of `w` columns. In the box no empty row stands
    /// between the options, and none is lit while nobody is at it.
    fn question(&self, th: &Theme, w: usize, room: usize, boxed: bool) -> (Vec<Line<'static>>, Vec<Opt>) {
        let s = self.step;
        let q = &self.ask.questions[s];
        let parsed: Vec<(String, Tags)> = q.options.iter().map(|o| tags::option_tags(&o.description)).collect();
        let qtys: Vec<Option<&tags::Qty>> = parsed.iter().map(|(_, t)| t.qty.as_ref()).collect();
        let bars = tags::bars(&qtys);
        // the largest bar's width, so every option's bar starts at one column
        let full = th.g.eighths[8].width() * usize::from(tags::BAR_MAX / 8);
        let picked = match self.takes() {
            true => Some(&self.given.picked[s]),
            false => self.sent_picks.get(s).filter(|_| self.ended.is_none()),
        };
        let rows: Vec<chrome::Row> = q
            .options
            .iter()
            .zip(&parsed)
            .enumerate()
            .map(|(i, (o, (text, t)))| {
                let drawn = bars.as_ref().map(|b| b[i]);
                // a qty has a line of its own
                let note = t.qty.as_ref().map_or_else(|| text.clone(), |q| without(text, &q.group));
                chrome::Row {
                    label: clean(&o.label),
                    note: clean_lines(&note),
                    mark: match picked.filter(|_| q.multi).map(|p| p.contains(&i)) {
                        None => String::new(),
                        Some(true) => "[x]".into(),
                        Some(false) => "[ ]".into(),
                    },
                    fact: recommended(t, text).then_some("Recommended"),
                    warning: warning(th, &[t]),
                    bar: bar(th, t, drawn),
                    bar_full: if drawn.is_some() { full } else { 0 },
                }
            })
            .collect();
        let (text, _) = tags::question_action(&q.text);
        let (mut lines, options) = chrome::question(
            th,
            &clean_lines(&text),
            &rows,
            if self.on { self.row() } else { usize::MAX },
            w - 1,
            w,
        );
        let dim = Style::new().fg(th.meta);
        if q.multi {
            // before the blank line that ends the head
            let at = lines.len() - 1;
            lines.splice(at..at, many("You can choose several.", w - 1, "", dim));
        }
        for l in &mut lines {
            l.spans.insert(0, Span::raw(" "));
        }
        let mut at = vec![];
        for (i, mut o) in options.into_iter().enumerate() {
            if i == self.row()
                && let Some(p) = &q.options[i].preview
            {
                let mark = if rows[i].mark.is_empty() { "" } else { "[ ] " };
                let pad = chrome::lead(th, true, i + 1, mark).width();
                o.lines.extend(preview(th, p, pad, w, cap(room)));
            }
            // the number is a key, so it has the color of one on each row; the lit row has it already
            if !(self.on && i == self.row()) {
                let first = o.lines.remove(0);
                let (key, label) = first.spans[0].content.split_at(1 + (i + 1).to_string().len());
                let mut spans = vec![
                    Span::styled(key.to_string(), chrome::name(th, true)),
                    Span::styled(label.to_string(), first.spans[0].style),
                ];
                spans.extend(first.spans.into_iter().skip(1));
                o.lines.insert(0, Line::from(spans));
            }
            if i > 0 && !boxed {
                lines.push(Line::default());
            }
            at.push(Opt {
                at: lines.len()..lines.len() + o.lines.len(),
                head: o.head,
                tags: parsed[i].1.clone(),
            });
            lines.extend(o.lines);
        }
        if self.writes() {
            lines.push(Line::default());
            let own = self.own_lines(th, w - 1, boxed.then(|| OWN.saturating_sub(self.said(th, w - 1).len()).max(1)));
            at.push(Opt {
                at: lines.len()..lines.len() + own.len(),
                head: 1,
                tags: Tags::default(),
            });
            lines.extend(own);
        }
        (lines, at)
    }

    /// What the row for own words asks for.
    fn own_says(&self) -> &'static str {
        if self.ask.plan { OWN_NO } else { "Type your own answer" }
    }

    /// The row for own words, in `w` columns after the mark's, at most `most` rows of them.
    fn own_lines(&self, th: &Theme, w: usize, most: Option<usize>) -> Vec<Line<'static>> {
        let own = &self.given.own[self.step];
        let (dim, text) = (Style::new().fg(th.meta), Style::new().fg(th.value));
        let lit = self.on && self.on_own();
        let mut rows = match lit {
            true => {
                let (mut all, at) = typed(&th.g, own, self.caret, w, text, cursor_style(th));
                if own.is_empty() && self.ended.is_none() {
                    all[0].push_span(Span::styled(format!(" {}", self.own_says()), dim));
                }
                let most = most.unwrap_or(all.len());
                let from = (at + 1).saturating_sub(most);
                all.into_iter().skip(from).take(most).collect()
            }
            false if own.trim().is_empty() && self.ended.is_some() => vec![Line::default()],
            false if own.trim().is_empty() => many(&format!("Or {}", self.own_says().to_lowercase()), w, "", dim),
            false if most.is_some() => vec![Line::styled(th.g.trunc(own.trim().lines().next().unwrap_or(""), w), text)],
            false => many(own, w, "", text),
        };
        for (i, l) in rows.iter_mut().enumerate() {
            l.spans.insert(0, chrome::lit(th, lit && i == 0));
        }
        rows
    }

    /// What it says of itself under the answers, in `w` columns.
    fn said(&self, th: &Theme, w: usize) -> Vec<Line<'static>> {
        match self.says() {
            (says, _) if says.is_empty() => vec![],
            (says, bad) => many(&says, w, " ", Style::new().fg(if bad { th.needs } else { th.meta })),
        }
    }

    fn help_rows(&self, g: &Glyphs) -> Vec<(String, String)> {
        let kv = |k: &str, v: &str| (crate::board::names(g, k), v.to_string());
        let gives = match self.ask.plan {
            true => vec![
                kv("Enter", "send this answer"),
                kv("1-9", "go to an answer"),
                kv("letters", &OWN_NO.to_lowercase()),
            ],
            false => vec![
                kv("Enter", "give the answer you are on, and send when it is the last one"),
                kv("1-9", "go to an answer, or pick it where you can choose several"),
                kv("space", "pick the answer you are on, where you can choose several"),
                kv("letters", "type your own answer"),
            ],
        };
        let moves = if self.ask.plan {
            "go to an answer"
        } else {
            "move to an answer or show a question"
        };
        let (first, click) = match self.enters() {
            _ if self.takes() => (gives, "; a second click on the answer gives it"),
            Enters::Line => {
                let says = "a new line. Only esc goes back while your words stand here";
                (vec![kv("Enter", says)], "")
            }
            Enters::Back => (vec![kv("Enter", "back")], ""),
            Enters::Opens => (
                vec![kv("Enter", "open the pane to answer")],
                "; a second click on the answer opens the pane",
            ),
            Enters::Nothing | Enters::Gives => (vec![], ""),
        };
        let mut rows = first;
        match self.ask.plan {
            true => rows.push(kv("↑ ↓", "scroll the plan, as the wheel and PgUp PgDn do")),
            false => rows.extend([
                kv("↑ ↓", "move, and scroll a long option"),
                kv("⇥ ⇧⇥", "change question"),
                kv("F2", "the risks, why one is suggested, and the action"),
            ]),
        }
        rows.extend([
            kv("click", &format!("{moves}{click}")),
            kv("esc", "back. What you typed is kept"),
            kv("F1", "this help"),
        ]);
        rows
    }

    /// The question in the box, `w` columns wide, with its own text where `head` says so, and which answer each line is of.
    /// None where the box is not for it: several questions, several answers to pick, or a preview.
    pub fn boxed(&self, th: &Theme, w: usize, head: bool) -> Option<Vec<(Line<'static>, Option<usize>)>> {
        let [q] = &self.ask.questions[..] else { return None };
        if self.ask.plan || q.multi || q.options.iter().any(|o| o.preview.is_some()) || self.help.is_some() || self.risks.is_some() {
            return None;
        }
        let (lines, options) = self.question(th, w, 0, true);
        let first = options.first().map_or(0, |o| o.at.start);
        let of = |i: usize| options.iter().position(|o| o.at.contains(&i));
        let all = lines.into_iter().enumerate().skip(if head { 0 } else { first });
        let mut out: Vec<_> = all.map(|(i, l)| (l, of(i))).collect();
        out.extend(self.said(th, w - 1).into_iter().map(|l| (l, None)));
        Some(out)
    }

    /// What the box says that `a` does at a plan.
    pub fn says_how(&self) -> &'static str {
        if self.takes() {
            " shows the plan and the answers"
        } else {
            " shows the plan"
        }
    }

    /// The key line while a person is at it. In the box esc goes to the board.
    pub fn hints(&self, th: &Theme, boxed: bool) -> Vec<(String, String)> {
        let q = &self.ask.questions[self.step];
        let updown = th.g.key_updown;
        let back = if boxed { "to the board" } else { "back" };
        let one = self.ask.questions.len() == 1;
        let digits = format!("1-{}", q.options.len().min(9));
        let enter = match self.enters() {
            Enters::Line => "new line",
            Enters::Nothing | Enters::Back => "",
            Enters::Opens => "open",
            Enters::Gives if self.last() => "send",
            Enters::Gives => "next",
        };
        let mut hints = if self.risks.is_some() {
            vec![("F2", "answers"), (updown, "move"), ("esc", "back")]
        } else {
            vec![
                ("Enter", enter),
                (digits.as_str(), if self.on_own() || !self.takes() { "" } else { "pick" }),
                ("F2", "risks"),
                (updown, if self.ask.plan { "scroll" } else { "move" }),
                (th.g.key_tab, "question"),
                ("F1", "keys"),
                ("esc", back),
            ]
        };
        hints.retain(|h| !(h.1.is_empty() || one && h.1 == "question") && (h.1 != "risks" || self.says_risk()));
        chrome::pairs(&hints)
    }

    /// Whether an answer of the question on screen has a risk: one it gives, no undo, or a tag that could not be read.
    fn says_risk(&self) -> bool {
        let q = &self.ask.questions[self.step];
        q.options.iter().any(|o| {
            let (text, t) = tags::option_tags(&o.description);
            t.risk.is_some() || t.undo == Some(false) || unread(&text)
        })
    }

    /// What the agent says of the risk of each answer of the question on screen.
    fn risk_lines(&self, th: &Theme, w: usize) -> Vec<Line<'static>> {
        let q = &self.ask.questions[self.step];
        let (value, dim) = (Style::new().fg(th.value), Style::new().fg(th.meta));
        let mut out = many("The agent wrote this, and nothing checks it.", w - 1, " ", dim);
        if let (_, Some(a)) = tags::question_action(&q.text) {
            out.extend(many(&action_words(&a), w - 1, " ", value));
        }
        for (i, o) in q.options.iter().enumerate() {
            let (text, t) = tags::option_tags(&o.description);
            out.push(Line::default());
            out.extend(many(&format!("{} {}", i + 1, clean(&o.label)), w - 1, " ", chrome::heading(th)));
            if let Some(says) = warning(th, &[&t]) {
                out.extend(many(&says.content, w - 1, "   ", says.style));
            }
            let risk = match t.risk {
                Some(Risk::Low) => Some("low risk"),
                Some(Risk::Medium) => Some("medium risk"),
                Some(Risk::High) => None,
                None if unread(&text) => None,
                None => Some("risk not given"),
            };
            let undo = (t.undo == Some(true)).then_some("can be undone");
            let says: Vec<&str> = risk.into_iter().chain(undo).collect();
            if !says.is_empty() {
                out.extend(many(&says.join(&format!(" {} ", th.g.dot)), w - 1, "   ", dim));
            }
            if unread(&text) {
                out.extend(many("A tag in its text could not be read.", w - 1, "   ", dim));
            }
            if let Some(why) = &t.rec {
                let why = clean(&why.replace('\n', " "));
                out.extend(many(&format!("The agent suggests it: {why}"), w - 1, "   ", dim));
            }
        }
        out
    }

    /// The window of a plan: its text, then a line across and the answers, while the agent takes one.
    fn lay_plan(&self, th: &Theme, inner: Rect) -> Laid {
        let (w, h) = (usize::from(inner.width), usize::from(inner.height));
        let q = &self.ask.questions[0];
        let lines = many(&clean_lines(&q.text), w, " ", Style::new().fg(th.value));
        let across = format!(" {}", th.g.plain.horizontal_top.repeat(w));
        let mut below = vec![Line::styled(across, Style::new().fg(th.faint))];
        let mut taps = vec![];
        let given = self.takes() || self.sending();
        for (i, o) in q.options.iter().enumerate().filter(|_| given) {
            let lit = self.on && i == self.row();
            taps.push((below.len(), i));
            below.push(Line::from(vec![
                chrome::lit(th, lit),
                Span::styled((i + 1).to_string(), chrome::name(th, true)),
                Span::styled(format!(" {}", th.g.trunc(&o.label, w.saturating_sub(2))), chrome::name(th, lit)),
            ]));
        }
        if self.writes() {
            for l in self.own_lines(th, w, Some((h / 3).max(1))) {
                taps.push((below.len(), q.options.len()));
                below.push(l);
            }
        }
        below.extend(self.said(th, w));
        // the row over the line across says what is left, and stands empty at the end, so that nothing moves
        let rows = h.saturating_sub(below.len() + 1).max(1);
        let top = self.top[0].min(lines.len().saturating_sub(rows));
        let left = lines.len() - (top + rows).min(lines.len());
        let mut more = if left > 0 { chrome::more(th, left) } else { Line::default() };
        more.spans.insert(0, Span::raw(" "));
        below.insert(0, more);
        taps.iter_mut().for_each(|t| t.0 += 1);
        Laid {
            inner,
            tabs: vec![],
            names: vec![],
            lines,
            options: vec![],
            below,
            taps,
            rows,
            top,
        }
    }

    /// The popup over `area`, as both [`Popup::key`] and [`Popup::render`] see it.
    fn lay(&self, th: &Theme, area: Rect) -> Laid {
        let inner = chrome::room(area).body;
        if self.ask.plan {
            return self.lay_plan(th, inner);
        }
        let w = inner.width as usize;
        let (tabs, names) = self.tabs(th, inner);
        // the tabs, then a blank row
        let rows = usize::from(inner.height).saturating_sub(if tabs.is_empty() { 0 } else { tabs.len() + 1 });
        // what it says of itself, after a blank row
        let mut said = if self.risks.is_some() { vec![] } else { self.said(th, w) };
        if !said.is_empty() {
            said.insert(0, Line::default());
        }
        let rows = rows.saturating_sub(said.len()).max(1);
        let (stored, (lines, options)) = match self.risks {
            Some(top) => (top, (self.risk_lines(th, w + 1), vec![])),
            None => (self.top[self.step], self.question(th, w + 1, rows, false)),
        };
        // The top stays while the cursor's lines have one in view, else it moves the least way
        // to bring its option in. The cursor's lines are its option's, and the first option's
        // start at the head, since the head is read on the way to it. So a tall option read
        // mid-way stays put, and a head taller than the view is read from its first line.
        let view = |rows: usize| {
            let top = stored.min(lines.len().saturating_sub(rows));
            let c = self.row();
            match options.get(c).map(|o| &o.at) {
                Some(r) if r.end <= top || c > 0 && r.start >= top + rows => shown(top, r, rows),
                _ => top,
            }
        };
        let warned = |last: usize| -> Vec<&Tags> { options.iter().filter(|o| o.at.start + o.head > last).map(|o| &o.tags).collect() };
        let (mut top, mut rows) = (view(rows), rows);
        let mut below = vec![];
        if warning(th, &warned(top + rows)).is_some() {
            // its row is taken from the lines'
            rows -= 1;
            top = view(rows);
            below.extend(warning(th, &warned(top + rows)).map(|says| {
                let n = Span::styled(
                    format!("{} {} more: ", th.g.ellipsis, lines.len() - top - rows),
                    Style::new().fg(th.meta),
                );
                let fits = 1 + n.width() + says.width() <= w + 1;
                let mut l = Line::from(vec![Span::raw(" ")]);
                l.spans.extend(fits.then_some(n));
                l.spans.push(says);
                l
            }));
        }
        below.extend(said);
        Laid {
            inner,
            tabs,
            names,
            lines,
            options,
            below,
            taps: vec![],
            rows,
            top,
        }
    }

    pub fn render(&self, f: &mut Frame, area: Rect, th: &Theme) -> chrome::Drawn {
        if let Some(card) = chrome::small(f, area, th, (MIN_W, MIN_H)) {
            return card;
        }
        if let Some(top) = self.help {
            return chrome::help(f, area, th, &self.help_rows(&th.g), top).2;
        }
        let b = self.lay(th, area);
        let n = self.ask.questions.len();
        let of = if self.ask.plan {
            "Plan".into()
        } else if n > 1 {
            format!("Question {} of {n}", self.step + 1)
        } else {
            "Question".into()
        };
        let from = format!("from {}", self.who);
        let last = (b.top + b.rows).min(b.lines.len());
        let shell = chrome::Shell {
            title: Some((&of, chrome::Fact::Name(&from))),
            hints: self.hints(th, false),
            count: if b.lines.len() > b.rows && !self.ask.plan {
                format!("{}-{last} of {}", b.top + 1, b.lines.len())
            } else {
                String::new()
            },
        };
        let mut drawn = shell.draw(f, area, th);
        let n = b.tabs.len() as u16;
        let [tabs, _, rest] = Layout::vertical([Constraint::Length(n), Constraint::Length(n.min(1)), Constraint::Min(0)]).areas(b.inner);
        f.render_widget(Paragraph::new(b.tabs), tabs);
        let rest = Rect {
            x: rest.x - 1,
            width: rest.width + 1,
            ..rest
        };
        // the name and the warning of the answer you are on stay in sight while you scroll through it
        let held = b
            .options
            .get(self.row())
            .filter(|o| (o.at.start + 1..o.at.end).contains(&b.top) && o.head < b.rows);
        let held = held.map_or(0..0, |o| o.at.start..o.at.start + o.head);
        let from = b.top + held.len();
        let on: Vec<usize> = held.chain(from..last).collect();
        for (i, at) in b.names.iter().enumerate() {
            drawn.add(*at, chrome::Hit::Answer(i));
        }
        let mut rows = DefaultHasher::new();
        self.step.hash(&mut rows);
        for (at, line) in rest.rows().zip(&on) {
            let option = b.options.iter().position(|o| o.at.contains(line));
            option.hash(&mut rows);
            if let Some(i) = option {
                drawn.add(at, chrome::Hit::Answer(b.names.len() + i));
            }
        }
        for &(row, i) in &b.taps {
            (row, i).hash(&mut rows);
            if let Some(at) = rest.rows().nth(b.rows + row) {
                drawn.add(at, chrome::Hit::Answer(i));
            }
        }
        // a tap that opens or folds a preview moves the answers, and the second half of a double tap is not for those
        drawn.list = Some(rows.finish());
        let mut lines: Vec<Line> = on.iter().map(|&i| b.lines[i].clone()).collect();
        lines.resize(b.rows, Line::default());
        lines.extend(b.below);
        f.render_widget(Paragraph::new(lines), rest);
        drawn
    }
}
