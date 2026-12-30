//! `cockpit-tui choose`: a script's question, with one row for each answer (#3238). It draws on /dev/tty and prints
//! the key of the row that was chosen. The first row is the safe answer: it is lit at the start, and esc means it.
//!
//! A key that came before the screen could be read answers nothing. It is judged as the panel judges its Enter, by
//! [`Input`] and [`Wait`], and [`Pace`] tells a paste from a press.
use crate::buttons::{TAP_GUARD_MS, Wait};
use crate::chrome::{self, Answer, Drawn, Fact, Hit, Shell};
use crate::panel::input::Input;
use crate::panel::view::{Came, Pace};
use crate::theme::{Glyphs, Theme};
use crate::{backend, out, pick};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::Rect;

const USAGE: &str =
    "usage: cockpit-tui choose <title> <kind> <fact> <question> <lost> <word for esc> <key> <answer> <note> [<key> <answer> <note>]...";
/// Under it the question and its rows do not fit.
pub const LEAST: (u16, u16) = pick::LEAST;

/// Whether `area` shows the whole question and its `n` rows.
pub fn fits(g: &Glyphs, question: &str, lost: &str, n: usize, area: Rect) -> bool {
    !chrome::too_small(area, LEAST) && chrome::choice_fits(g, question, lost, n, chrome::room(area).body)
}

struct Row {
    key: char,
    text: String,
    note: String,
}

struct Screen {
    title: String,
    fact: String,
    /// how a long fact is cut
    kind: fn(&str) -> Fact<'_>,
    question: String,
    lost: String,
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
    let [title, kind, fact, question, lost, esc, rows @ ..] = args else {
        return None;
    };
    let kind: fn(&str) -> Fact<'_> = match kind.as_str() {
        "name" => |s| Fact::Name(s),
        "place" => |s| Fact::Place(s),
        _ => return None,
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
        kind,
        question: question.split('\n').map(pick::clean).collect::<Vec<_>>().join("\n"),
        lost: pick::clean(lost),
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

    /// Whether the window has no room for the question with its rows.
    fn too_small(&self, g: &Glyphs, area: Rect) -> bool {
        !fits(g, &self.question, &self.lost, self.rows.len(), area)
    }

    fn shown(&self, g: &Glyphs, area: Rect) -> Shown {
        match self.help {
            _ if self.too_small(g, area) => Shown::TooSmall,
            Some(_) => Shown::Help,
            None => Shown::Question,
        }
    }

    /// A question with a yes and a no has the board's look and key line, and no letters on its rows.
    fn yes_no(&self) -> bool {
        self.rows.iter().map(|r| r.key).eq(['n', 'y'])
    }

    /// The row that a tap on it chooses: the first one lights it, as an answer may not be undone.
    fn tap(&mut self, i: usize) -> Option<usize> {
        (std::mem::replace(&mut self.lit, i) == i).then_some(i)
    }

    /// The row that `k` chooses over `area`, once keys are taken.
    fn key(&mut self, g: &Glyphs, k: KeyEvent, area: Rect) -> Option<usize> {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let back = k.code == KeyCode::Esc || ctrl && k.code == KeyCode::Char('c');
        if self.too_small(g, area) {
            return back.then_some(0);
        }
        if let Some(top) = self.help {
            self.help = chrome::help_scroll(k.code, top, &self.help_rows(g), area);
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

    fn render(&self, f: &mut Frame, area: Rect, th: &Theme) -> Drawn {
        if let Some(card) = chrome::small(f, area, th, LEAST) {
            return card;
        }
        if let Some(top) = self.help {
            return chrome::help(f, area, th, &self.help_rows(&th.g), top).2;
        }
        let kv = |k: &str, v: &str| (k.to_string(), v.to_string());
        let mut drawn = Shell {
            title: Some((&self.title, (self.kind)(&self.fact))),
            hints: if self.yes_no() {
                let verb = self.rows[1].text.split(' ').next().unwrap_or_default().to_lowercase();
                crate::board::confirm_hints(&th.g, &verb, &self.esc, Some(self.lit))
            } else {
                vec![
                    kv("Enter", "choose"),
                    kv(th.g.key_updown, "move"),
                    kv("?", "keys"),
                    kv("esc", &self.esc),
                ]
            },
            count: String::new(),
        }
        .draw(f, area, th);
        let rows: Vec<Answer> = self
            .rows
            .iter()
            .map(|r| Answer {
                key: Some(r.key).filter(|_| !self.yes_no()),
                text: &r.text,
                note: &r.note,
            })
            .collect();
        let body = chrome::room(area).body;
        let ask = chrome::Choice {
            say: &self.question,
            lost: &self.lost,
            rows: &rows,
            lit: Some(self.lit),
        };
        chrome::choice(f, area, body, th, &ask, &mut drawn);
        drawn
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
        let mut drawn = Drawn::default();
        let area = match term.draw(|f| drawn = s.render(f, f.area(), &th)) {
            Ok(drawn) => drawn.area,
            Err(e) => break Err(e),
        };
        wait.frame(s.shown(&th.g, area), ms(), TAP_GUARD_MS);
        let (at, k) = match input.next(&mut wait, None) {
            Ok(Some((at, Event::Key(k)))) if k.kind != KeyEventKind::Release => (at, k),
            Ok(Some((at, Event::Mouse(m)))) => {
                let down = m.kind == MouseEventKind::Down(MouseButton::Left);
                if down && wait.press(at, true) {
                    let chosen = match drawn.at(&m) {
                        Some(Hit::Answer(i)) => s.tap(i),
                        // a tap on the hint of a row lights the row first, as one on the row does
                        Some(Hit::Key(k)) => match s.rows.iter().position(|r| k.code == KeyCode::Char(r.key)) {
                            Some(i) => s.tap(i),
                            None => s.key(&th.g, k, area),
                        },
                        Some(Hit::Row(_)) | None => None,
                    };
                    if let Some(i) = chosen {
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
    // the rest of a double tap or a double Enter must not reach the program behind this one
    let mut quiet = Wait::<()>::default();
    quiet.guard_taps(ms());
    while chosen.is_ok() && !quiet.takes_tap() {
        match input.next(&mut quiet, None) {
            Ok(Some((at, Event::Key(_)))) => quiet.guard_taps(at),
            Ok(Some((at, Event::Mouse(m)))) if matches!(m.kind, MouseEventKind::Down(_)) => quiet.guard_taps(at),
            Ok(_) => {}
            Err(_) => break,
        }
    }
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
