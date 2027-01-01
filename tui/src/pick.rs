//! The picker: rows in, one key out. It replaces fzf in the session picker, the
//! branch picker and open-at-line. Like the board it never mutates: the chosen
//! key goes to stdout and the caller acts on it.
//!
//! Rows arrive on stdin as `<key>\t<display>`, so the keys come from /dev/tty and
//! the screen is drawn there too: stdout is the answer, and `$(...)` would swallow
//! a UI drawn on it.
use crate::backend::{self, WideCellBackend};
use crate::chrome::{self, Areas, Drawn, Hit, Input, Shell, Taps};
use crate::data::State;
use crate::theme::{Glyphs, Theme};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::Terminal;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{Read, Write};
use std::ops::Range;
use unicode_width::UnicodeWidthStr;

/// Below this, in columns and rows, a list shows the card in its place.
pub const LEAST: (u16, u16) = (28, 12);
/// The preview needs a list worth reading beside it.
const PREVIEW_MIN_W: u16 = 60;
/// A wheel notch, in rows.
const WHEEL: usize = 3;
/// Rows and preview are text for a person: a runaway producer must not fill memory.
const MAX_INPUT: usize = 8 << 20;
const MAX_PREVIEW: u64 = 64 << 10;

pub struct Row {
    /// Raw bytes: a path need not be UTF-8, and the caller gets exactly what it sent.
    pub key: Vec<u8>,
    pub text: String,
}

#[derive(Debug)]
pub struct Opts {
    pub title: String,
    /// Said dim after the title in a popup's border.
    pub fact: String,
    pub header: String,
    /// A path, read once before the screen opens.
    pub preview: Option<String>,
    /// `--copy`: alt-c answers with the row's key too, but exits 10 instead of 0.
    pub copy: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Continue,
    Choose(Vec<u8>),
    /// alt-c on a row, when the caller asked for it (`Opts::copy`).
    Copy(Vec<u8>),
    Cancel,
}

pub struct Pick {
    pub rows: Vec<Row>,
    pub query: String,
    /// Indexes into `rows` that match `query`, in input order.
    pub shown: Vec<usize>,
    /// An index into `shown`.
    pub sel: usize,
    pub top: usize,
    pub help: Option<usize>,
    /// The view's name, and a short fact after it.
    title: String,
    pub fact: String,
    /// what the fact is: a folder, unless the view says that it is a name
    pub kind: chrome::Kind,
    /// Shown in place of the count of the rows, for a caller with rows that are nothing to find.
    pub count: Option<String>,
    /// the columns and rows under which the card stands in its place
    pub least: (u16, u16),
    /// One row for each of its lines, each cut to the width.
    pub header: String,
    pub preview: Option<String>,
    /// The rows of the preview that say what failed.
    pub failed: Range<usize>,
    /// The state marks in the preview: the row and the column of each, and its colour.
    pub marks: Vec<(u16, u16, Color)>,
    pub copy: bool,
    /// The rows of its help ([`chrome::help`]). A caller with keys of its own sets them.
    pub keys: Vec<(String, String)>,
    /// What the search line asks for in place of "Find", and the text typed for it.
    pub entry: Option<(&'static str, String)>,
    /// The list's share of the width when a preview sits beside it.
    pub list_pct: u16,
    /// Whether printable keys type a filter. A picker whose letters are commands sets it off: it
    /// then has no search line, and letters, ⌫ and ^U reach no query.
    pub filter: bool,
    /// Rows between the list and the key line that the caller draws in, [`Geo::part`].
    pub below: u16,
    /// Whether that part stands right of the list, behind a line, in place of under it.
    pub beside: bool,
    /// Whether the keys go to the search line. A caller with a box of its own below sets it off meanwhile.
    pub cursor: bool,
}

/// Characters that reorder what is drawn: the direction marks and the bidi
/// embeddings, overrides and isolates. A row could otherwise display one name and
/// print another. U+200C and U+200D stay: Persian, Indic scripts and emoji need them.
pub(crate) fn is_bidi(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// A character that can break a line or reorder what it shows: a control character (ESC, BEL,
/// the C1 range), a line or paragraph separator (U+2028, U+2029: Unicode's Zl and Zp, the whole
/// of both) or a bidi character ([`is_bidi`]). [`clean`], `restore::escaped` and
/// `action::sanitize` share this rule.
pub(crate) fn breaks_line(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') || is_bidi(c)
}

/// Untrusted text made safe to draw on one line: a tab is a space, and any other character
/// [`breaks_line`] names is dropped. A check that a text holds none compares it with this.
/// `restore::escaped` shows such a character instead, where the reader must see what is there.
pub fn clean(s: &str) -> String {
    s.chars()
        .filter_map(|c| match c {
            '\t' => Some(' '),
            c if breaks_line(c) => None,
            c => Some(c),
        })
        .collect()
}

/// `s` with each control character a space, the C1 range (U+0080 to U+009F) too: a terminal can take
/// U+009B as `ESC [`. The one such map (#2563), `pub` for tui/examples/panel_eval. The shell's is
/// `[[:cntrl:]]` in lib/pane.sh's `pane_refusal`, lib/fmt.sh's `err_line` and lib/tui.sh's
/// `pinned_fields`, which takes in C1 in a UTF-8 locale and not in C.
pub fn spaced(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

/// #1096: `s` as `display-message -l` shows it. tmux draws a message's `##` as `#` and `#[` as a
/// style even with `-l`, so each `#` goes doubled, as scripts/lib/fmt.sh's `dmsg` sends it, and
/// a character [`breaks_line`] names goes as [`clean`] drops it. [`crate::resume::in_folder`]'s
/// message and `accounts auto`'s move (#1604).
pub(crate) fn shown_text(s: &str) -> String {
    clean(s).replace('#', "##")
}

/// What a message starts with that is an error of cockpit's, as scripts/lib/fmt.sh's ERR_MARK: a style that draws nothing,
/// for which @cockpit_look_error makes tmux's message line red.
const ERR_MARK: &str = "#[nodim]";

/// [`shown_text`] of an error, what kept cockpit from doing what was asked.
pub(crate) fn shown_error(s: &str) -> String {
    format!("{ERR_MARK}{}", shown_text(s))
}

/// `clean` per line, keeping the line breaks.
pub(crate) fn clean_lines(s: &str) -> String {
    s.lines().map(clean).collect::<Vec<_>>().join("\n")
}

/// `<key>\t<display>` per line, as bytes. No tab: the line is both. A line with
/// no key is skipped, since choosing it would print nothing. The display is
/// decoded lossily; the key never is.
pub fn parse_rows(input: &[u8]) -> Vec<Row> {
    input
        .split(|&b| b == b'\n')
        .filter_map(|l| {
            let l = l.strip_suffix(b"\r").unwrap_or(l);
            let (key, text) = match l.iter().position(|&b| b == b'\t') {
                Some(i) => (&l[..i], &l[i + 1..]),
                None => (l, l),
            };
            (!key.is_empty()).then(|| Row {
                key: key.to_vec(),
                text: clean(&String::from_utf8_lossy(text)),
            })
        })
        .collect()
}

/// Lines that have a tab but nothing before it: the rows `parse_rows` skips. A
/// line with no tab at all is its own key, so it is never counted.
pub fn keyless(input: &[u8]) -> usize {
    input.split(|&b| b == b'\n').filter(|l| l.first() == Some(&b'\t')).count()
}

/// The one stderr line for them, or `None` when nothing was skipped.
pub fn keyless_note(n: usize) -> Option<String> {
    (n > 0).then(|| format!("cockpit-tui: pick: skipped {n} row{} with no key", if n == 1 { "" } else { "s" }))
}

/// At most `cap` bytes, ending on a line boundary so a key is never cut; and
/// whether anything was dropped.
pub fn cap_input(mut b: Vec<u8>, cap: usize) -> (Vec<u8>, bool) {
    if b.len() <= cap {
        return (b, false);
    }
    let end = b[..=cap].iter().rposition(|&c| c == b'\n').map_or(0, |i| i + 1);
    b.truncate(end);
    (b, true)
}

/// Writes the answer. 0 for a chosen key, 10 for a copied one (alt-c), 1 for a
/// cancel, 2 when stdout is gone.
pub fn answer(out: &mut impl Write, o: &Outcome) -> i32 {
    let (k, ok) = match o {
        Outcome::Choose(k) => (k, 0),
        Outcome::Copy(k) => (k, 10),
        _ => return 1,
    };
    match out.write_all(k).and_then(|_| out.write_all(b"\n")).and_then(|_| out.flush()) {
        Ok(()) => ok,
        Err(e) => {
            crate::out::err_line(format_args!("cockpit-tui: pick: cannot write the key: {e}"));
            2
        }
    }
}

/// Case-insensitive substring over the display text; the indexes that match.
pub fn filter(rows: &[Row], q: &str) -> Vec<usize> {
    let q = q.to_lowercase();
    (0..rows.len())
        .filter(|&i| q.is_empty() || rows[i].text.to_lowercase().contains(&q))
        .collect()
}

pub fn parse_args(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts {
        title: "Pick".into(),
        fact: String::new(),
        header: String::new(),
        preview: None,
        copy: false,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let slot = match a.as_str() {
            "--title" => &mut o.title,
            "--fact" => &mut o.fact,
            "--header" => &mut o.header,
            "--copy" => {
                o.copy = true;
                continue;
            }
            "--preview" => {
                o.preview = Some(it.next().ok_or("--preview needs a file")?.clone());
                continue;
            }
            other => return Err(format!("unknown argument {other}")),
        };
        *slot = it.next().ok_or_else(|| format!("{a} needs a value"))?.clone();
    }
    Ok(o)
}

/// Under the limit the card hides the list, so only its way out does anything.
pub fn too_small(area: Rect) -> bool {
    chrome::too_small(area, LEAST)
}

pub struct Geo {
    find: Rect,
    header: Rect,
    /// the rows, with the column left of them for the lit row's mark
    pub list: Rect,
    pub preview: Option<Rect>,
    /// Where the caller draws, under the list or beside it.
    pub part: Rect,
    line: Option<Rect>,
    /// The row under a list with a part beside it that has more rows than fit, for the caller to say so.
    pub under: Option<Rect>,
}

pub fn geo(area: Rect, p: &Pick) -> Geo {
    let [find, header, body, part] = Layout::vertical([
        Constraint::Length(u16::from(p.filter)),
        Constraint::Length(p.header.lines().count() as u16),
        Constraint::Min(0),
        Constraint::Length(if p.beside { 0 } else { p.below }),
    ])
    .areas(p.frame(area).body);
    let (list, preview) = if p.preview.is_some() && area.width >= PREVIEW_MIN_W {
        let [list, pv] = Layout::horizontal([Constraint::Percentage(p.list_pct), Constraint::Percentage(100 - p.list_pct)]).areas(body);
        // a blank column between a row and the preview's line
        let list = Rect {
            width: list.width.saturating_sub(1),
            ..list
        };
        (list, Some(pv))
    } else {
        (body, None)
    };
    let (list, line, part) = if p.beside {
        let [list, _, line, _, part] = Layout::horizontal([
            Constraint::Percentage(45),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .areas(list);
        (list, Some(line), part)
    } else {
        (list, None, part)
    };
    let (list, under) = if p.beside && p.shown.len() > usize::from(list.height) {
        let [list, under] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(list);
        (list, Some(under))
    } else {
        (list, None)
    };
    let list = Rect {
        x: list.x.saturating_sub(1),
        width: list.width + 1,
        ..list
    };
    Geo {
        find,
        header,
        list,
        preview,
        part,
        line,
        under,
    }
}

impl Pick {
    pub fn new(rows: Vec<Row>, o: &Opts, preview_text: Option<String>) -> Self {
        let shown = filter(&rows, "");
        Self {
            rows,
            query: String::new(),
            shown,
            sel: 0,
            top: 0,
            help: None,
            title: clean(&o.title),
            fact: clean(&o.fact),
            kind: |s| chrome::Fact::Place(s),
            count: None,
            least: LEAST,
            header: clean(&o.header.replace('\n', " ")),
            preview: preview_text.map(|t| clean_lines(&t)),
            copy: o.copy,
            marks: vec![],
            keys: help_rows_for(&Glyphs::unicode(), o.copy),
            entry: None,
            list_pct: 40,
            filter: true,
            below: 0,
            beside: false,
            cursor: true,
            failed: 0..0,
        }
    }

    /// New rows for a list that is open, a refresh. The query stays; the
    /// selection stays on the row with the same key, else on its old place.
    pub fn set_rows(&mut self, rows: Vec<Row>, area: Rect) {
        let kept = self.shown.get(self.sel).map(|&i| self.rows[i].key.clone());
        self.rows = rows;
        self.shown = filter(&self.rows, &self.query);
        if let Some(k) = kept
            && let Some(at) = self.shown.iter().position(|&i| self.rows[i].key == k)
        {
            self.sel = at;
        }
        self.clamp(area);
    }

    /// The parts of the frame around this list.
    pub fn frame(&self, area: Rect) -> Areas {
        chrome::room(area)
    }

    /// The frame's title. In a list with a search the fact is for a popup's border alone, as the line under the
    /// search says it too.
    pub fn titled(&self) -> Option<(&str, chrome::Fact<'_>)> {
        let said = !self.filter || chrome::popup().is_some();
        Some((&self.title, (self.kind)(if said { &self.fact } else { "" })))
    }

    /// The row lit of those shown, as "3 of 12".
    fn count(&self) -> String {
        match &self.count {
            Some(c) => c.clone(),
            None if self.rows.is_empty() => String::new(),
            None if self.shown.is_empty() => format!("0 of {}", self.rows.len()),
            None => format!("{} of {}", self.sel + 1, self.shown.len()),
        }
    }

    fn room(&self, area: Rect) -> usize {
        geo(area, self).list.height as usize
    }

    /// Keeps the selection on a row and the window around it. A screen calls it before each draw.
    pub fn clamp(&mut self, area: Rect) {
        let room = self.room(area).max(1);
        self.sel = self.sel.min(self.shown.len().saturating_sub(1));
        self.top = self.top.min(self.shown.len().saturating_sub(room));
        if self.sel < self.top {
            self.top = self.sel;
        } else if self.sel >= self.top + room {
            self.top = self.sel + 1 - room;
        }
    }

    fn requery(&mut self, area: Rect) {
        self.shown = filter(&self.rows, &self.query);
        self.sel = 0;
        self.top = 0;
        self.clamp(area);
    }

    fn choose(&self) -> Outcome {
        match self.shown.get(self.sel) {
            Some(&i) => Outcome::Choose(self.rows[i].key.clone()),
            None => Outcome::Continue,
        }
    }

    fn copy_row(&self) -> Outcome {
        match self.choose() {
            Outcome::Choose(k) => Outcome::Copy(k),
            o => o,
        }
    }

    /// With `filter` on, the picker is a text-entry screen: every printable key is a letter of
    /// the query, so nothing a person types first is a command. With it off, letters, ⌫ and ^U
    /// do nothing here, and the screen on top gives letters their meaning.
    pub fn key(&mut self, k: KeyEvent, area: Rect) -> Outcome {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if (ctrl && k.code == KeyCode::Char('c')) || (k.code == KeyCode::Esc && self.help.is_none()) {
            return Outcome::Cancel;
        }
        if chrome::too_small(area, self.least) {
            self.help = None;
            return Outcome::Continue;
        }
        if let Some(t) = self.help {
            // any key but a scroll key closes it, and never acts
            self.help = chrome::help_scroll(k.code, t, &self.keys, area);
            return Outcome::Continue;
        }
        let last = self.shown.len().saturating_sub(1);
        let code = match (ctrl, k.code) {
            (true, KeyCode::Char('n')) => KeyCode::Down,
            (true, KeyCode::Char('p')) => KeyCode::Up,
            (_, c) => c,
        };
        match code {
            KeyCode::Enter => return self.choose(),
            KeyCode::Char('c') if self.copy && k.modifiers.contains(KeyModifiers::ALT) => {
                return self.copy_row();
            }
            KeyCode::F(1) => self.help = Some(0),
            KeyCode::Char('?') if !self.filter => self.help = Some(0),
            KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown => {
                if let Some(s) = chrome::scroll(code, self.sel, last, self.room(area)) {
                    self.sel = s;
                }
            }
            KeyCode::Home => self.sel = 0,
            KeyCode::End => self.sel = last,
            KeyCode::Backspace if self.filter => {
                // with nothing to delete the selection stays where it is
                if self.query.pop().is_some() {
                    self.requery(area);
                }
            }
            KeyCode::Char('u') if ctrl && self.filter => {
                if !self.query.is_empty() {
                    self.query.clear();
                    self.requery(area);
                }
            }
            // Shift is how a capital arrives; Ctrl and Alt make a chord, not a letter
            KeyCode::Char(c) if self.filter && k.modifiers.difference(KeyModifiers::SHIFT).is_empty() => {
                self.query.push(c);
                self.requery(area);
            }
            _ => {}
        }
        self.clamp(area);
        Outcome::Continue
    }

    /// A tap on row `i` of those shown lights it, and one on the lit row chooses it: true. So a stray tap never
    /// chooses, and what a row does is read first.
    pub fn tap(&mut self, i: usize) -> bool {
        std::mem::replace(&mut self.sel, i.min(self.shown.len().saturating_sub(1))) == i
    }

    /// The wheel scrolls the window, and the selection stays in it.
    pub fn wheel(&mut self, m: MouseEvent, area: Rect) {
        if chrome::too_small(area, self.least) || self.help.is_some() {
            return;
        }
        let room = self.room(area);
        self.top = match m.kind {
            MouseEventKind::ScrollDown => (self.top + WHEEL).min(self.shown.len().saturating_sub(room)),
            MouseEventKind::ScrollUp => self.top.saturating_sub(WHEEL),
            _ => return,
        };
        self.sel = self
            .sel
            .clamp(self.top, (self.top + room.max(1) - 1).min(self.shown.len().saturating_sub(1)));
    }
}

/// Section heading rows have an empty key (see `chrome::help`).
pub fn help_rows(g: &Glyphs) -> Vec<(String, String)> {
    help_rows_for(g, false)
}

/// `copy`: the picker was started with `--copy`, so alt-c is a key.
pub fn help_rows_for(g: &Glyphs, copy: bool) -> Vec<(String, String)> {
    let r = |k: &str, v: &str| (k.to_string(), v.to_string());
    let mut rows = vec![
        r("", "type"),
        r("any key", "adds to the search, also j k q and ?"),
        r("⌫  ^U", "delete a letter, clear the search"),
        r("", "move"),
        r(&format!("{}  ^N ^P", g.key_updown), "one row"),
        r("PgUp PgDn", "a page"),
        r("Home End", "the first, the last"),
        r("click", "choose a row; a second click opens it"),
        r("wheel", "scroll"),
        r("", "act"),
        r("Enter", "open it"),
        r("", "leave"),
        r("esc  ^C", "close"),
        r("F1", "this help"),
    ];
    if copy {
        // Under Enter, found by its key so a new row cannot shift it.
        let at = rows.iter().position(|(k, _)| k == "Enter").map_or(rows.len(), |i| i + 1);
        rows.insert(at, r("alt-c", "copy its path"));
    }
    rows
}

fn hints(g: &Glyphs, copy: bool) -> Vec<(String, String)> {
    let mut v = vec![("Enter", "open")];
    if copy {
        v.push(("alt-c", "copy"));
    }
    v.extend([(g.key_updown, "move"), ("F1", "keys"), ("esc", "close")]);
    chrome::pairs(&v)
}

/// A row drawn by its caller: its index in [`Pick::rows`], whether it is lit, the cells it has. The mark of
/// the lit row is [`list`]'s.
pub type RowFn<'a> = &'a dyn Fn(usize, bool, usize) -> Line<'static>;

/// What a caller changes about the screen without redrawing it: the key line's hints, the `F1` help, each
/// row's line, and the words for an empty list. A `None` keeps the picker's own.
#[derive(Default)]
pub struct Look<'a> {
    pub hints: Option<Vec<(String, String)>>,
    /// the hints as the words of tablet mode, [`chrome::chips`]
    pub chips: bool,
    pub row: Option<RowFn<'a>>,
    pub empty: Option<String>,
    /// whether the header says what happened, so that a mark at its start gives its colour
    pub note: bool,
    /// how many agents are in each state, after the header
    pub counts: Vec<(State, usize)>,
}

pub fn render(f: &mut Frame, area: Rect, p: &Pick, th: &Theme) -> Drawn {
    render_with(f, area, p, th, &Look::default())
}

pub fn render_with(f: &mut Frame, area: Rect, p: &Pick, th: &Theme, look: &Look) -> Drawn {
    if let Some(card) = chrome::small(f, area, th, p.least) {
        return card;
    }
    if let Some(top) = p.help {
        return chrome::help(f, area, th, &p.keys, top).2;
    }
    let mut hints = look.hints.clone().unwrap_or_else(|| hints(&th.g, p.copy));
    let mut count = p.count();
    let keys = chrome::room(area).keys;
    let (mut words, mut taps) = (vec![], vec![]);
    if look.chips {
        let w = usize::from(keys.width);
        (words, taps) = chrome::chips(th, &std::mem::take(&mut hints), w);
        if words.first().is_some_and(|r| !chrome::counts(r.width(), &count, w)) {
            count.clear();
        }
    }
    let shell = Shell {
        title: p.titled(),
        hints,
        count,
    };
    let mut drawn = shell.draw(f, area, th);
    if let Some(row) = words.into_iter().next() {
        let w = row.width() as u16;
        f.render_widget(row, Rect { width: w, ..keys });
    }
    for (at, key) in taps.into_iter().filter(|(at, _)| at.y == 0) {
        let at = Rect {
            x: keys.x + at.x,
            y: keys.y,
            ..at
        };
        drawn.add(at, Hit::Key(key));
    }
    let g = geo(area, p);
    let value = Style::new().fg(th.value);
    if p.filter {
        find_line(f, g.find, p, th);
    }
    let w = usize::from(g.header.width);
    let counts = look.counts.iter().map(|(state, n)| {
        let (mark, colour) = th.glyph(*state);
        Span::styled(format!(" {mark}{n}"), Style::new().fg(colour))
    });
    let counts: Vec<Span> = counts.collect();
    // the counts stand after the last line, whose text gives way to them
    let left = w.saturating_sub(counts.iter().map(Span::width).sum());
    let last = p.header.lines().count().saturating_sub(1);
    let mut header = p
        .header
        .lines()
        .map(|l| {
            (
                l,
                if look.note {
                    chrome::said(th, l, th.meta)
                } else {
                    Style::new().fg(th.meta)
                },
            )
        })
        .enumerate()
        .map(|(i, (l, st))| Line::styled(th.g.trunc(l, if i == last { left } else { w }), st))
        .collect::<Vec<_>>();
    if let Some(line) = header.last_mut() {
        line.spans.extend(counts);
    }
    f.render_widget(Paragraph::new(header), g.header);
    list(f, g.list, p, th, look, &mut drawn);
    let b = Block::new()
        .borders(Borders::LEFT)
        .border_set(th.g.round)
        .border_style(Style::new().fg(th.faint));
    if let Some(line) = g.line {
        f.render_widget(&b, line);
    }
    if let Some(pv) = g.preview {
        let inner = b.inner(pv);
        f.render_widget(b, pv);
        let inner = Rect {
            x: inner.x + 1,
            width: inner.width.saturating_sub(1),
            ..inner
        };
        let text = p.preview.as_deref().unwrap_or_default();
        let mut lines = chrome::cut(th, text, usize::from(inner.width), usize::from(inner.height), value);
        for line in lines.iter_mut().take(p.failed.end).skip(p.failed.start) {
            line.style = Style::new().fg(th.needs);
        }
        f.render_widget(Paragraph::new(lines), inner);
        for &(row, col, c) in &p.marks {
            let at = Rect::new(inner.x + col, inner.y + row, 1, 1).intersection(inner);
            f.buffer_mut().set_style(at, Style::new().fg(c));
        }
    }
    drawn
}

fn find_line(f: &mut Frame, r: Rect, p: &Pick, th: &Theme) {
    let (asks, text) = p.entry.as_ref().map_or(("Find", &p.query), |(asks, text)| (*asks, text));
    let room = usize::from(r.width).saturating_sub(asks.width() + 3);
    let line = vec![
        Span::styled(format!("{asks}: "), Style::new().fg(th.meta)),
        Span::styled(th.g.trunc_left(text, room), Style::new().fg(th.value)),
        Span::styled(if p.cursor { th.g.cursor } else { "" }, Style::new().fg(th.accent)),
    ];
    f.render_widget(Line::from(line), r);
}

fn list(f: &mut Frame, r: Rect, p: &Pick, th: &Theme, look: &Look, drawn: &mut Drawn) {
    let w = usize::from(r.width).saturating_sub(1);
    let mut rows = DefaultHasher::new();
    p.shown.iter().for_each(|&i| p.rows[i].key.hash(&mut rows));
    drawn.list = Some(rows.finish());
    if p.shown.is_empty() {
        let own = || format!("Nothing matches \"{}\". ^U clears the search.", p.query);
        let said = chrome::wrap(&look.empty.clone().unwrap_or_else(own), w.max(1));
        let dim = Style::new().fg(th.meta);
        let lines = said.into_iter().map(|l| Line::styled(format!(" {l}"), dim));
        f.render_widget(Paragraph::new(lines.collect::<Vec<_>>()), r);
        return;
    }
    for (at, row) in (p.top..p.shown.len()).zip(r.rows()) {
        let (i, sel) = (p.shown[at], at == p.sel);
        let mut line = look.row.map_or_else(
            || Line::styled(th.g.trunc_middle(&p.rows[i].text, w), chrome::name(th, sel)),
            |draw| draw(i, sel, w),
        );
        line.spans.insert(0, chrome::lit(th, sel));
        f.render_widget(line, row);
        drawn.add(row, Hit::Row(at));
    }
}

const USAGE: &str = "cockpit-tui pick [--title <text>] [--fact <text>] [--header <text>] \
[--preview <file>] [--copy]  (rows on stdin: <key>TAB<display>)";

/// The screen both pickers draw on: /dev/tty in raw mode on the alternate
/// screen with the mouse on. `Err` is the exit code, after saying why on stderr.
pub fn open_screen(who: &str) -> Result<Terminal<WideCellBackend<std::fs::File>>, i32> {
    let tty = match std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty") {
        Ok(t) => t,
        Err(e) => {
            crate::out::err_line(format_args!("cockpit-tui: {who}: no terminal to draw on: {e}"));
            return Err(2);
        }
    };
    if let Err(e) = backend::open_input(|| backend::restore(backend::Screen::Tty, false)) {
        crate::out::err_line(format_args!("cockpit-tui: {who}: no usable terminal: {e}"));
        return Err(2);
    }
    crate::panics::on_panic(|| backend::restore(backend::Screen::Tty, false));
    crossterm::terminal::enable_raw_mode()
        .and_then(|_| {
            let mut t = tty;
            t.write_all(format!("\x1b[?1049h{}", backend::MOUSE_ON).as_bytes())?;
            Terminal::new(WideCellBackend::new(t))
        })
        .map_err(|e| {
            backend::restore(backend::Screen::Tty, false);
            crate::out::err_line(format_args!("cockpit-tui: {who}: {e}"));
            2
        })
}

/// A terminal's size as a rect.
pub fn screen(t: &Terminal<WideCellBackend<std::fs::File>>) -> Rect {
    let s = t.size().unwrap_or_default();
    Rect::new(0, 0, s.width, s.height)
}

fn read_limited(r: impl Read, cap: u64) -> std::io::Result<Vec<u8>> {
    let mut b = Vec::new();
    r.take(cap).read_to_end(&mut b)?;
    Ok(b)
}

/// Exit 0 with the key on stdout, 1 for esc, q or no rows (stdout empty), 2 for
/// a bad argument or no terminal.
pub fn main(args: &[String]) -> i32 {
    let o = match parse_args(args) {
        Ok(o) => o,
        Err(e) => {
            crate::out::err_line(format_args!("cockpit-tui: pick: {e}\n{USAGE}"));
            return 2;
        }
    };
    let preview = match &o.preview {
        None => None,
        Some(f) => match std::fs::File::open(f).and_then(|f| read_limited(f, MAX_PREVIEW)) {
            Ok(t) => Some(String::from_utf8_lossy(&t).into_owned()),
            Err(e) => {
                crate::out::err_line(format_args!("cockpit-tui: pick: cannot read {f}: {e}"));
                return 2;
            }
        },
    };
    let input = match read_limited(std::io::stdin().lock(), MAX_INPUT as u64 + 1) {
        Ok(s) => s,
        Err(e) => {
            crate::out::err_line(format_args!("cockpit-tui: pick: cannot read the rows: {e}"));
            return 2;
        }
    };
    let (input, cut) = cap_input(input, MAX_INPUT);
    let rows = parse_rows(&input);
    let note = keyless_note(keyless(&input));
    if rows.is_empty() {
        if let Some(n) = note {
            crate::out::err_line(format_args!("{n}"));
        }
        return 1;
    }
    let th = Theme::load();
    let mut p = Pick::new(rows, &o, preview);
    p.keys = help_rows_for(&th.g, o.copy);
    if cut {
        let note = format!("(first {} rows)", p.rows.len());
        p.header = if p.header.is_empty() {
            note
        } else {
            format!("{}  {note}", p.header)
        };
    }
    let mut term = match open_screen("pick") {
        Ok(t) => t,
        Err(c) => return c,
    };
    let mut taps = Taps::default();
    let out = loop {
        let area = screen(&term);
        p.clamp(area);
        if taps.draw(&mut term, |f| render(f, f.area(), &p, &th)).is_err() {
            break Outcome::Cancel;
        }
        match taps.next(None) {
            Ok(Some(Input::Key(k))) => match p.key(k, area) {
                Outcome::Continue => {}
                o => break o,
            },
            Ok(Some(Input::Row(i))) if p.tap(i) => match p.key(KeyCode::Enter.into(), area) {
                Outcome::Continue => {}
                o => break o,
            },
            Ok(Some(Input::Mouse(m))) => p.wheel(m, area),
            Ok(_) => {}
            Err(_) => break Outcome::Cancel,
        }
    };
    drop(term);
    backend::restore(backend::Screen::Tty, false);
    if let Some(n) = note {
        crate::out::err_line(format_args!("{n}"));
    }
    answer(&mut std::io::stdout().lock(), &out)
}
