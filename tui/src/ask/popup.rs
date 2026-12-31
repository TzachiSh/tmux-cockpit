//! The question window (#1506, #3238): `a` on a `!` row whose pane has an open AskUserQuestion shows its questions
//! in place of the board, to read. The answer is given in the pane, which Enter opens. The ask comes from the board's
//! snapshot ([`crate::data::Pane::ask`]), so the window reads no transcript and starts no process.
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
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use unicode_width::UnicodeWidthStr;

/// Narrower or shorter than this the options have no room.
const MIN_W: u16 = 40;
const MIN_H: u16 = 10;

pub struct Popup {
    pub ask: Ask,
    /// the name of the agent that asks
    who: String,
    /// the question on screen
    pub step: usize,
    /// the cursor in each question
    pub cur: Vec<usize>,
    /// the first line of the question's risks while `i` shows them
    pub risks: Option<usize>,
    /// the `?` help's scroll offset while it is open
    pub help: Option<usize>,
    /// each question's first line on screen; 0 at open
    pub top: Vec<usize>,
}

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
    /// what the last row says of the options below it, where one of them has a warning
    below: Option<Line<'static>>,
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

fn help_rows(g: &Glyphs) -> Vec<(String, String)> {
    let kv = |k: &str, v: &str| (crate::board::names(g, k), v.to_string());
    vec![
        kv("Enter", "open the pane to answer"),
        kv("↑ ↓ j k", "move, and scroll a long option"),
        kv("← → ⇥ ⇧⇥", "change question"),
        kv("i", "the risks, why one is suggested, and the action"),
        kv(
            "click",
            "move to an answer or show a question; a second click on the answer opens the pane",
        ),
        kv("esc q", "back"),
        kv("? F1", "this help"),
    ]
}

impl Popup {
    /// The window on the first question of `ask`, which the agent `who` asks.
    pub fn open(ask: Ask, who: &str) -> Self {
        let n = ask.questions.len();
        Self {
            ask,
            who: clean(who),
            step: 0,
            cur: vec![0; n],
            risks: None,
            help: None,
            top: vec![0; n],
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
            self.help = chrome::help_scroll(code, t, &help_rows(&th.g), area);
            return Step::Stay;
        }
        let small = chrome::too_small(area, (MIN_W, MIN_H));
        if self.risks.is_some() && !small && matches!(code, KeyCode::Esc | KeyCode::Char('q' | 'i')) {
            self.risks = None;
            return Step::Stay;
        }
        if small || matches!(code, KeyCode::Esc | KeyCode::Char('q')) {
            return Step::Close;
        }
        match code {
            KeyCode::Enter => return Step::Jump,
            KeyCode::Char('?') | KeyCode::F(1) => self.help = Some(0),
            KeyCode::Char('i') => self.risks = Some(0),
            KeyCode::Left | KeyCode::BackTab => self.go(self.step.saturating_sub(1)),
            KeyCode::Right | KeyCode::Tab => self.go((self.step + 1).min(self.ask.questions.len().saturating_sub(1))),
            KeyCode::Up | KeyCode::Char('k') => self.mv(th, area, true),
            KeyCode::Down | KeyCode::Char('j') => self.mv(th, area, false),
            _ => {}
        }
        Step::Stay
    }

    /// Shows question `step`.
    fn go(&mut self, step: usize) {
        if std::mem::replace(&mut self.step, step) != step {
            self.risks = self.risks.map(|_| 0);
        }
    }

    /// A tap on row `i` over `area`, the tabs counted before the answers, as [`Popup::render`] adds them. One on a tab
    /// shows its question. One on an answer moves the cursor there, and on the answer that has it does what Enter does: true.
    pub fn tap(&mut self, th: &Theme, i: usize, area: Rect) -> bool {
        let b = self.lay(th, area);
        let Some(option) = i.checked_sub(b.names.len()) else {
            self.go(i);
            return false;
        };
        if option == self.cur[self.step] {
            return true;
        }
        if option < b.options.len() {
            self.light(th, area, option, b.top);
        }
        false
    }

    /// Moves the cursor to option `next`, and the first line on screen from `top` as far as brings it into view.
    fn light(&mut self, th: &Theme, area: Rect, next: usize, top: usize) {
        let s = self.step;
        self.top[s] = top;
        self.cur[s] = next;
        // the option as it draws with the cursor on it: only then does its preview
        // show, and the one left behind folds, which can leave top past the last one
        // the lines allow, so the move starts from the top that lay draws (#2665)
        let moved = self.lay(th, area);
        self.top[s] = shown(moved.top, &moved.options[next].at, moved.rows);
    }

    /// ↑ (`up`) or ↓ over `area`. On a question: a line within the cursor's option while it runs
    /// past the view, else the cursor to the next option, brought into view; ↑ on the first
    /// option scrolls on up to the question's head. In the risks: a line.
    fn mv(&mut self, th: &Theme, area: Rect, up: bool) {
        let b = self.lay(th, area);
        let s = self.step;
        let t = b.top;
        if self.risks.is_some() {
            self.risks = Some(if up { t.saturating_sub(1) } else { t + 1 });
            return;
        }
        let c = self.cur[s];
        // with no options the head is all there is to read
        let at = b.options.get(c).map(|o| o.at.clone()).unwrap_or(0..b.lines.len());
        self.top[s] = if up && at.start < t {
            t - 1
        } else if !up && at.end > t + b.rows {
            t + 1
        } else if up && c == 0 {
            t.saturating_sub(1)
        } else {
            let next = if up { c - 1 } else { c + 1 };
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
            let name = th.g.trunc(&clean(&q.header), w);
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
    /// the cursor's with its preview under it, capped for `room` rows on screen (#2665). The mark of the lit
    /// option stands in the margin, the first of `w` columns.
    fn question(&self, th: &Theme, w: usize, room: usize) -> (Vec<Line<'static>>, Vec<Opt>) {
        let s = self.step;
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
                // a qty has a line of its own
                let note = t.qty.as_ref().map_or_else(|| text.clone(), |q| without(text, &q.group));
                chrome::Row {
                    label: clean(&o.label),
                    note: clean_lines(&note),
                    mark: String::new(),
                    fact: recommended(t, text).then_some("Recommended"),
                    warning: warning(th, &[t]),
                    bar: bar(th, t, drawn),
                    bar_full: if drawn.is_some() { full } else { 0 },
                }
            })
            .collect();
        let (text, _) = tags::question_action(&q.text);
        let (mut lines, options) = chrome::question(th, &clean_lines(&text), &rows, self.cur[s], w - 1, w);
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
            if i == self.cur[s]
                && let Some(p) = &q.options[i].preview
            {
                let pad = chrome::lead(th, true, i + 1, "").width();
                o.lines.extend(preview(th, p, pad, w, cap(room)));
            }
            if i > 0 {
                lines.push(Line::default());
            }
            at.push(Opt {
                at: lines.len()..lines.len() + o.lines.len(),
                head: o.head,
                tags: parsed[i].1.clone(),
            });
            lines.extend(o.lines);
        }
        (lines, at)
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

    /// The popup over `area`, as both [`Popup::key`] and [`Popup::render`] see it.
    fn lay(&self, th: &Theme, area: Rect) -> Laid {
        let inner = chrome::room(area).body;
        let w = inner.width as usize;
        let (tabs, names) = self.tabs(th, inner);
        // the tabs, then a blank row
        let rows = usize::from(inner.height).saturating_sub(if tabs.is_empty() { 0 } else { tabs.len() + 1 });
        let (stored, (lines, options)) = match self.risks {
            Some(top) => (top, (self.risk_lines(th, w + 1), vec![])),
            None => (self.top[self.step], self.question(th, w + 1, rows)),
        };
        // The top stays while the cursor's lines have one in view, else it moves the least way
        // to bring its option in. The cursor's lines are its option's, and the first option's
        // start at the head, since the head is read on the way to it. So a tall option read
        // mid-way stays put, and a head taller than the view is read from its first line.
        let view = |rows: usize| {
            let top = stored.min(lines.len().saturating_sub(rows));
            let c = self.cur.get(self.step).copied().unwrap_or(0);
            match options.get(c).map(|o| &o.at) {
                Some(r) if r.end <= top || c > 0 && r.start >= top + rows => shown(top, r, rows),
                _ => top,
            }
        };
        let warned = |last: usize| -> Vec<&Tags> { options.iter().filter(|o| o.at.start + o.head > last).map(|o| &o.tags).collect() };
        let (mut top, mut rows) = (view(rows), rows);
        let mut below = None;
        if warning(th, &warned(top + rows)).is_some() {
            // its row is taken from the lines'
            rows -= 1;
            top = view(rows);
            below = warning(th, &warned(top + rows)).map(|says| {
                let n = Span::styled(
                    format!("{} {} more: ", th.g.ellipsis, lines.len() - top - rows),
                    Style::new().fg(th.meta),
                );
                let fits = 1 + n.width() + says.width() <= w + 1;
                let mut l = Line::from(vec![Span::raw(" ")]);
                l.spans.extend(fits.then_some(n));
                l.spans.push(says);
                l
            });
        }
        Laid {
            inner,
            tabs,
            names,
            lines,
            options,
            below,
            rows,
            top,
        }
    }

    pub fn render(&self, f: &mut Frame, area: Rect, th: &Theme) -> chrome::Drawn {
        if let Some(card) = chrome::small(f, area, th, (MIN_W, MIN_H)) {
            return card;
        }
        if let Some(top) = self.help {
            return chrome::help(f, area, th, &help_rows(&th.g), top).2;
        }
        let b = self.lay(th, area);
        let n = self.ask.questions.len();
        let of = if n > 1 {
            format!("Question {} of {n}", self.step + 1)
        } else {
            "Question".into()
        };
        let from = format!("from {}", self.who);
        let (updown, sides) = (th.g.key_updown, if th.g.ascii { "left/right" } else { "←→" });
        let i = if self.risks.is_some() { "answers" } else { "risks" };
        let mut hints = vec![
            ("Enter", "open"),
            (updown, "move"),
            (sides, "question"),
            ("i", i),
            ("?", "keys"),
            ("esc", "back"),
        ];
        hints.retain(|h| (n > 1 || h.0 != sides) && (h.0 != "i" || self.risks.is_some() || self.says_risk()));
        // the arrows go before `i`, which only this line and the help name
        for arrow in [updown, sides] {
            if !chrome::hints_fit(&hints, b.inner.width.into()) {
                hints.retain(|h| h.0 != arrow);
            }
        }
        let last = (b.top + b.rows).min(b.lines.len());
        let shell = chrome::Shell {
            title: Some((&of, chrome::Fact::Name(&from))),
            hints: chrome::pairs(&hints),
            count: if b.lines.len() > b.rows {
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
        let held = self
            .cur
            .get(self.step)
            .and_then(|&c| b.options.get(c))
            .filter(|o| (o.at.start + 1..o.at.end).contains(&b.top) && o.head < b.rows);
        let held = held.map_or(0..0, |o| o.at.start..o.at.start + o.head);
        let from = b.top + held.len();
        let on: Vec<usize> = held.chain(from..last).collect();
        for (i, at) in b.names.iter().enumerate() {
            drawn.add(*at, chrome::Hit::Row(i));
        }
        let mut rows = DefaultHasher::new();
        self.step.hash(&mut rows);
        for (at, line) in rest.rows().zip(&on) {
            let option = b.options.iter().position(|o| o.at.contains(line));
            option.hash(&mut rows);
            if let Some(i) = option {
                drawn.add(at, chrome::Hit::Row(b.names.len() + i));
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
