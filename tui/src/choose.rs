//! `cockpit-tui choose`: a script's question, with one row for each answer (#3238). It draws on /dev/tty and prints
//! the key of the row that was chosen. The first row is the safe answer: it is lit at the start, and esc means it.
//!
//! A key that came before the screen could be read answers nothing. It is judged as the panel judges its Enter, by
//! [`Input`] and [`Wait`], and [`Pace`] tells a paste from a press.
use crate::buttons::{TAP_GUARD_MS, Wait};
use crate::chrome::{self, Shell};
use crate::panel::input::Input;
use crate::panel::view::{Came, Pace, many, plain, styled};
use crate::theme::{Glyphs, Theme};
use crate::{backend, out, pick};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

const USAGE: &str = "usage: cockpit-tui choose <title> <fact> <question> <word for esc> <key> <answer> <note> [<key> <answer> <note>]...";
/// Under it the question and its rows do not fit.
pub const LEAST: (u16, u16) = (pick::MIN_W, pick::MIN_H);

struct Row {
    key: char,
    text: String,
    note: String,
}

struct Screen {
    title: String,
    fact: String,
    question: String,
    esc: String,
    rows: Vec<Row>,
    lit: usize,
    /// The help's first row while it is open.
    help: Option<usize>,
}

/// What a frame shows. An Enter, a key of a row or a tap that was meant for another one answers nothing.
#[derive(PartialEq)]
enum Shown {
    TooSmall,
    Help,
    Question,
}

fn parse(args: &[String]) -> Option<Screen> {
    let [title, fact, question, esc, rows @ ..] = args else {
        return None;
    };
    let (rows, rest) = rows.as_chunks::<3>();
    let rows: Vec<Row> = rows
        .iter()
        .map(|[key, text, note]| {
            let mut key = key.chars();
            Some(Row {
                key: key.next().filter(|_| key.next().is_none())?,
                text: pick::clean(text),
                note: pick::clean(note),
            })
        })
        .collect::<Option<_>>()?;
    (rest.is_empty() && !rows.is_empty()).then(|| Screen {
        title: pick::clean(title),
        fact: pick::clean(fact),
        question: pick::clean(question),
        esc: pick::clean(esc),
        rows,
        lit: 0,
        help: None,
    })
}

impl Screen {
    fn help_rows(&self, g: &Glyphs) -> Vec<(String, String)> {
        let kv = |k: &str, v: &str| (k.to_string(), v.to_string());
        let mut ks = vec![kv("Enter", "choose the lit row"), kv(g.key_updown, "move")];
        ks.extend(self.rows.iter().map(|r| (r.key.into(), r.text.clone())));
        ks.push(kv("esc q", &self.rows[0].text));
        ks
    }

    fn shown(&self, area: Rect) -> Shown {
        match self.help {
            _ if chrome::too_small(area, LEAST) => Shown::TooSmall,
            Some(_) => Shown::Help,
            None => Shown::Question,
        }
    }

    /// Where the question and the rows go in `area`, and the lines before the first row.
    fn lines(&self, area: Rect, th: &Theme) -> (Rect, Vec<Line<'static>>) {
        let body = chrome::areas(area, true).body;
        // the lit row's mark stands in the margin, so the rows' keys stand under the question
        let at = Rect {
            x: area.x,
            width: body.right().saturating_sub(area.x),
            ..body
        };
        let margin = " ".repeat(usize::from(body.x - area.x));
        let mut lines = vec![];
        if body.y == area.y + 1 {
            lines.push(plain("")); // a low window has no empty row under its title
        }
        lines.extend(many(&self.question, usize::from(at.width), &margin, Style::new().fg(th.value)));
        lines.push(plain(""));
        (at, lines)
    }

    /// The row that a tap over `area` chooses: the first one on a row lights it, as an answer may not be undone.
    fn tap(&mut self, th: &Theme, m: MouseEvent, area: Rect) -> Option<usize> {
        let (at, before) = self.lines(area, th);
        let y = usize::from(m.row).checked_sub(usize::from(at.y) + before.len())?;
        if !at.contains((m.column, m.row).into()) || y >= self.rows.len() {
            return None;
        }
        (std::mem::replace(&mut self.lit, y) == y).then_some(y)
    }

    /// The row that `k` chooses over `area`, once keys are taken.
    fn key(&mut self, g: &Glyphs, k: KeyEvent, area: Rect) -> Option<usize> {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let back = k.code == KeyCode::Esc || ctrl && k.code == KeyCode::Char('c');
        if chrome::too_small(area, LEAST) {
            return back.then_some(0);
        }
        if let Some(top) = self.help {
            let rows = chrome::help_room(area);
            self.help = chrome::scroll(k.code, top, self.help_rows(g).len().saturating_sub(rows), rows);
            return None;
        }
        match k.code {
            _ if back => return Some(0),
            KeyCode::Enter => return Some(self.lit),
            KeyCode::Up => self.lit = self.lit.saturating_sub(1),
            KeyCode::Down => self.lit = (self.lit + 1).min(self.rows.len() - 1),
            KeyCode::F(1) => self.help = Some(0),
            KeyCode::Char(c) if !ctrl && !k.modifiers.contains(KeyModifiers::ALT) => match c {
                '?' => self.help = Some(0),
                'q' => return Some(0),
                c => return self.rows.iter().position(|r| r.key == c),
            },
            _ => {}
        }
        None
    }

    fn render(&self, f: &mut Frame, area: Rect, th: &Theme) {
        if chrome::small(f, area, th, LEAST) {
            return;
        }
        if let Some(top) = self.help {
            chrome::help(f, area, th, &self.help_rows(&th.g), top);
            return;
        }
        let kv = |k: &str, v: &str| (k.to_string(), v.to_string());
        Shell {
            title: Some((&self.title, &self.fact)),
            hints: vec![
                kv("Enter", "choose"),
                kv(th.g.key_updown, "move"),
                kv("?", "keys"),
                kv("esc", &self.esc),
            ],
            count: String::new(),
        }
        .draw(f, area, th);
        let (at, mut lines) = self.lines(area, th);
        let wide = self.rows.iter().map(|r| r.text.width()).max().unwrap_or(0);
        for (i, r) in self.rows.iter().enumerate() {
            lines.push(self.row(th, r, i == self.lit, wide, usize::from(at.width)));
        }
        f.render_widget(Paragraph::new(lines), at);
    }

    fn row(&self, th: &Theme, r: &Row, lit: bool, wide: usize, w: usize) -> Line<'static> {
        let head = format!("{} {}  ", if lit { th.g.active } else { " " }, r.key);
        let text = format!("{}{}", r.text, " ".repeat(wide - r.text.width()));
        let text = th.g.trunc(&text, w.saturating_sub(head.width()));
        let left = w.saturating_sub(head.width() + text.width() + 3);
        if !lit {
            let dim = Style::new().fg(th.meta);
            let mut l = styled(format!("{head}{text}"), Style::new().fg(th.value));
            l.push_span(Span::styled(format!("   {}", th.g.trunc(&r.note, left)), dim));
            return l;
        }
        let bold = Style::new().fg(th.value).add_modifier(Modifier::BOLD);
        let (bar, rest) = head.split_at(th.g.active.len());
        Line::from(vec![
            Span::styled(bar.to_string(), Style::new().fg(th.accent)),
            Span::styled(format!("{rest}{text}   {}", th.g.trunc(&r.note, left)), bold),
        ])
    }
}

/// 0 with the key of the chosen row on stdout, 2 with a line on stderr for wrong arguments or no terminal.
pub fn main(args: &[String]) -> i32 {
    let Some(mut s) = parse(args) else {
        out::err_line(USAGE);
        return 2;
    };
    let th = Theme::load();
    let mut term = match pick::open_screen("choose") {
        Ok(t) => t,
        Err(code) => return code,
    };
    let born = std::time::Instant::now();
    let ms = move || born.elapsed().as_millis() as u64;
    let (mut input, reader) = Input::start(ms);
    let (mut wait, mut pace) = (Wait::default(), Pace::default());
    let chosen = loop {
        // as it was drawn: the window may have grown since, and what it shows then nobody has read
        let area = match term.draw(|f| s.render(f, f.area(), &th)) {
            Ok(drawn) => drawn.area,
            Err(e) => break Err(e),
        };
        wait.frame(s.shown(area), ms(), TAP_GUARD_MS);
        let (at, k) = match input.next(&mut wait, None) {
            Ok(Some((at, Event::Key(k)))) if k.kind != KeyEventKind::Release => (at, k),
            Ok(Some((at, Event::Mouse(m)))) => {
                let down = m.kind == MouseEventKind::Down(MouseButton::Left);
                if down && wait.takes_tap() && s.shown(area) == Shown::Question {
                    wait.guard_taps(at); // the second half of a double tap chooses nothing
                    if let Some(i) = s.tap(&th, m, area) {
                        break Ok(s.rows[i].key);
                    }
                }
                continue;
            }
            Ok(_) => continue,
            Err(e) => break Err(e),
        };
        let alone = match input.more(at) {
            Ok(more) => pace.came(k.code, at, more) == Came::Alone,
            Err(e) => break Err(e),
        };
        let takes = match k.code {
            // the help answers nothing, and the question has a wait of its own once it is back
            _ if s.help.is_some() => true,
            // one that came too soon starts no new wait, so a second one soon after it is taken
            KeyCode::Esc | KeyCode::Char('q') => wait.over(),
            _ => wait.takes_enter(at),
        };
        if !(alone && takes) {
            continue;
        }
        if let Some(i) = s.key(&th.g, k, area) {
            break Ok(s.rows[i].key);
        }
    };
    input.end(reader);
    drop(term);
    backend::restore(backend::Screen::Tty, false);
    match chosen {
        Ok(key) => {
            out::line(key);
            0
        }
        Err(e) => {
            out::err_line(format_args!("cockpit-tui: choose: {e}"));
            2
        }
    }
}
