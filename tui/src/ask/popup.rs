//! The question window (#1506, #3238): `a` on a ▲ row whose pane has an open AskUserQuestion shows its questions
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
    /// the question's head and its options, or its risks. The first column of each is the margin.
    lines: Vec<Line<'static>>,
    /// each option's lines among them
    options: Vec<Range<usize>>,
    /// the rows they get under the tabs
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
    /// open the pane, as `↵` on its row does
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

/// Whether an option gets "Recommended" (#1505): not one the agent tagged `risk: high` or `undo: no`, and not one
/// whose `text` holds a `[risk:` or `[undo:`, in any case, that the parse left there.
fn recommended(t: &Tags, text: &str) -> bool {
    let low = text.to_ascii_lowercase();
    let unread = low.contains("[risk:") || low.contains("[undo:");
    t.rec.is_some() && !unread && t.risk != Some(Risk::High) && t.undo != Some(false)
}

const NO_UNDO: &str = "can't be undone";

/// What always shows under an option: a high risk, and that it can't be undone.
fn warning(th: &Theme, t: &Tags) -> Option<Span<'static>> {
    let high = (t.risk == Some(Risk::High)).then_some("high risk");
    let words: Vec<&str> = high.into_iter().chain((t.undo == Some(false)).then_some(NO_UNDO)).collect();
    let says = words.join(&format!(" {} ", th.g.dot));
    (!words.is_empty()).then(|| Span::styled(format!("{} {says}", th.g.warn), Style::new().fg(th.error)))
}

/// An option's bar line, when the question's quantities compare (`eighths` is its bar from [`tags::bars`]): the
/// qty's name, the bar in the label's colour, one for every option, and the number and unit as the tag wrote them.
/// The bar takes no accent, since the longest bar may be on the riskiest option.
fn bar(th: &Theme, t: &Tags, eighths: Option<u16>) -> Vec<Span<'static>> {
    let (Some(q), Some(n)) = (&t.qty, eighths) else { return vec![] };
    let dim = Style::new().fg(th.meta);
    let mut out = vec![Span::styled(q.name.clone(), dim)];
    let (e, n) = (&th.g.eighths, usize::from(n));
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

const BADGE: &str = "Recommended";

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
        kv("↵", "open the pane to answer"),
        kv("↑ ↓ j k", "move, and scroll a long option"),
        kv("← → ⇥ ⇧⇥", "change question"),
        kv("i", "the risks of the answers"),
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
            let rows = chrome::help_room(area);
            self.help = chrome::scroll(code, t, help_rows(&th.g).len().saturating_sub(rows), rows);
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
        let s = self.step;
        match code {
            KeyCode::Enter => return Step::Jump,
            KeyCode::Char('?') | KeyCode::F(1) => self.help = Some(0),
            KeyCode::Char('i') => self.risks = Some(0),
            KeyCode::Left | KeyCode::BackTab => self.step = s.saturating_sub(1),
            KeyCode::Right | KeyCode::Tab => self.step = (s + 1).min(self.ask.questions.len().saturating_sub(1)),
            KeyCode::Up | KeyCode::Char('k') => self.mv(th, area, true),
            KeyCode::Down | KeyCode::Char('j') => self.mv(th, area, false),
            _ => {}
        }
        if s != self.step {
            self.risks = self.risks.map(|_| 0);
        }
        Step::Stay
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
        let t = {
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

    /// The questions' names, the one on screen lit. They wrap between names at `w`, and one wider than `w` is cut.
    fn tabs(&self, th: &Theme, w: usize) -> Vec<Line<'static>> {
        if self.ask.questions.len() < 2 {
            return vec![];
        }
        const APART: usize = 3;
        let (mut out, mut spans, mut used) = (vec![], vec![], 0);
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
            used += name.width();
            let st = if i == self.step {
                chrome::name(th, true)
            } else {
                Style::new().fg(th.meta)
            };
            spans.push(Span::styled(name, st));
        }
        out.push(Line::from(spans));
        out
    }

    /// The question on screen, through the one question view, and the lines each option takes,
    /// the cursor's with its preview under it, capped for `room` rows on screen (#2665). The mark of the lit
    /// option stands in the margin, the first of `w` columns.
    fn question(&self, th: &Theme, w: usize, room: usize) -> (Vec<Line<'static>>, Vec<Range<usize>>) {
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
                // a qty leaves the text only where its bar takes its place
                let note = match (&t.qty, drawn) {
                    (Some(q), Some(_)) => without(text, &q.group),
                    _ => text.clone(),
                };
                chrome::Row {
                    label: clean(&o.label),
                    note: clean_lines(&note),
                    mark: String::new(),
                    badge: None,
                    meta: warning(th, t).into_iter().map(|says| vec![says]).collect(),
                    bar: bar(th, t, drawn),
                    bar_full: if drawn.is_some() { full } else { 0 },
                }
            })
            .collect();
        let (text, _) = tags::question_action(&q.text);
        let (mut lines, options) = chrome::question(th, &clean_lines(&text), &rows, self.cur[s], w - 1, 0);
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
            let pad = chrome::lead(th, true, i + 1, "").width();
            let (text, t) = &parsed[i];
            if recommended(t, text) {
                let gap = w.saturating_sub(o[0].width() + BADGE.width());
                if gap >= 2 {
                    o[0].spans.push(Span::styled(format!("{}{BADGE}", " ".repeat(gap)), dim));
                } else {
                    o.insert(1, Line::styled(format!("{}{BADGE}", " ".repeat(pad)), dim));
                }
            }
            if i == self.cur[s]
                && let Some(p) = &q.options[i].preview
            {
                o.extend(preview(th, p, pad, w, cap(room)));
            }
            if i > 0 {
                lines.push(Line::default());
            }
            at.push(lines.len()..lines.len() + o.len());
            lines.extend(o);
        }
        (lines, at)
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
            let (_, t) = tags::option_tags(&o.description);
            out.push(Line::default());
            out.extend(many(&format!("{} {}", i + 1, clean(&o.label)), w - 1, " ", chrome::heading(th)));
            if let Some(says) = warning(th, &t) {
                out.extend(many(&says.content, w - 1, "   ", says.style));
            }
            let risk = match t.risk {
                Some(Risk::Low) => Some("low risk"),
                Some(Risk::Medium) => Some("medium risk"),
                Some(Risk::High) => None,
                None => Some("risk not given"),
            };
            let undo = (t.undo == Some(true)).then_some("can be undone");
            let says: Vec<&str> = risk.into_iter().chain(undo).collect();
            if !says.is_empty() {
                out.extend(many(&says.join(&format!(" {} ", th.g.dot)), w - 1, "   ", dim));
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
        let tabs = self.tabs(th, w);
        // the tabs, then a blank row
        let rows = usize::from(inner.height).saturating_sub(if tabs.is_empty() { 0 } else { tabs.len() + 1 });
        let (stored, (lines, options)) = match self.risks {
            Some(top) => (top, (self.risk_lines(th, w + 1), vec![])),
            None => (self.top[self.step], self.question(th, w + 1, rows)),
        };
        let top = stored.min(lines.len().saturating_sub(rows));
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
            inner,
            tabs,
            lines,
            options,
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
        let mut hints = vec![("Enter", "open pane"), (th.g.key_updown, "move")];
        // narrower, the key line has no room for it beside `?`
        if n > 1 && area.width >= 50 {
            hints.push((if th.g.ascii { "left/right" } else { "←→" }, "question"));
        }
        hints.extend([
            ("i", if self.risks.is_some() { "answers" } else { "risks" }),
            ("?", "keys"),
            ("esc", "back"),
        ]);
        let last = (b.top + b.rows).min(b.lines.len());
        let shell = chrome::Shell {
            title: Some((&of, &from)),
            hints: chrome::pairs(&hints),
            count: if b.lines.len() > b.rows {
                format!("{}-{last} of {}", b.top + 1, b.lines.len())
            } else {
                String::new()
            },
        };
        let drawn = shell.draw(f, area, th);
        let n = b.tabs.len() as u16;
        let [tabs, _, rest] = Layout::vertical([Constraint::Length(n), Constraint::Length(n.min(1)), Constraint::Min(0)]).areas(b.inner);
        f.render_widget(Paragraph::new(b.tabs), tabs);
        let rest = Rect {
            x: rest.x - 1,
            width: rest.width + 1,
            ..rest
        };
        f.render_widget(Paragraph::new(b.lines.into_iter().skip(b.top).collect::<Vec<_>>()), rest);
        drawn
    }
}
