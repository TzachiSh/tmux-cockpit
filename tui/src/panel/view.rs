//! The panel's screens and its event loop. Every body is wrapped by hand: a
//! ratatui `Wrap` panics on double-width graphemes (#2679).
use super::agents::Agents;
use super::app::{
    AS_IS, App, Asked, BoxAt, Cure, DRAFT_COUNT, Do, InputKind, KINDS, Level, MAX_DRAFT, OWN_WORDS, QUICK, SentHidden, Tap, View, assumed,
    boundary, written,
};
use super::commands;
use super::envelope::{Flow, OutType};
use super::input::Input;
use super::last::Size;
use super::request::Call;
use super::reuse::{Edit, Kind, Plan, Reuse, spaced};
use super::saved::{Key, List, NAME_MAX};
use super::template::Form;
use super::words::{Cell, Picks};
use crate::board::Waiting;
use crate::buttons::{self, Button};
use crate::highlight::{self, Role};
use crate::theme::{Glyphs, Theme};
use crossterm::event::{Event, KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// app.rs words its warnings in the unicode tier: the ascii tier swaps the glyphs in.
fn tiered(g: &Glyphs, s: &str) -> String {
    if !g.ascii {
        return s.to_string();
    }
    let u = Glyphs::unicode();
    s.replace(u.warn, g.warn).replace(u.ndash, g.ndash)
}

/// The columns `s` takes, per grapheme cluster, as the buffer draws it.
pub fn width(s: &str) -> usize {
    s.graphemes(true).map(|g| g.width()).sum()
}

/// Word wrap to `w` columns, splitting a word longer than the line. Widths are
/// per grapheme cluster, as the buffer draws them: ❤️ is 2 columns, not 1.
/// Each word is measured once and the line's width kept as it grows, and a
/// long word is cut in one pass over its graphemes: re-measuring the line for
/// every word and re-copying a long word's rest for every cut cost a 120 KB
/// answer tens of milliseconds a frame, and one long word seconds (#352).
pub fn wrap(text: &str, w: usize) -> Vec<String> {
    let w = w.max(4);
    let mut out = Vec::new();
    for para in text.split('\n') {
        // Indentation is meaning in code and YAML: the first line keeps it.
        let body = para.trim_start_matches(' ');
        let indent = (para.len() - body.len()).min(w / 2);
        let (mut line, mut used) = (" ".repeat(indent), indent);
        let mut fresh = true;
        for word in body.split(' ') {
            let (gap, ww) = (usize::from(!fresh), width(word));
            if used + gap + ww <= w {
                if !fresh {
                    line.push(' ');
                }
                line.push_str(word);
                used += gap + ww;
                fresh = false;
                continue;
            }
            // a word that does not fit starts a row of its own, without the indent
            if !fresh {
                out.push(std::mem::take(&mut line));
            }
            fresh = false;
            let (mut from, mut run) = (0, 0);
            for (i, g) in word.grapheme_indices(true) {
                let gw = g.width();
                // a grapheme wider than the line takes a row of its own, with no
                // empty one before it (#658)
                if run + gw > w && i > from {
                    out.push(word[from..i].to_string());
                    (from, run) = (i, 0);
                }
                run += gw;
            }
            (line, used) = (word[from..].to_string(), run);
        }
        out.push(line);
    }
    out
}

/// A row's places for a cursor: the offset it takes there, and its column.
type Stops = Vec<(usize, usize)>;

/// The rows of a text box `w` columns wide, each with its stops, then the cursor's own row and column.
/// Rows are visual: the box word-wraps with the cursor glyph in it (`typed`), so this lays the text out
/// the same way and reads each grapheme's column back off the rows [`wrap`] made.
fn laid(text: &str, cur: Option<usize>, w: usize) -> (Vec<Stops>, (usize, usize)) {
    // one unit per drawn grapheme: (text, the offset a cursor there takes)
    let c = cur.map(|c| boundary(text, c));
    let mut units: Vec<(&str, Option<usize>)> = Vec::new();
    let mut glyph = usize::MAX;
    for (o, g) in text.grapheme_indices(true).chain([(text.len(), "")]) {
        if Some(o) == c {
            glyph = units.len();
            units.push(("|", None));
        }
        match g {
            "" => {}
            // `many` makes a tab 4 spaces before wrapping
            "\t" => units.extend([(" ", Some(o)), (" ", None), (" ", None), (" ", None)]),
            g => units.push((g, Some(o))),
        }
    }
    units.push(("\n", Some(text.len())));
    let (mut rows, mut here) = (Vec::new(), (0, 0));
    let mut i = 0;
    while i < units.len() {
        let n = units[i..].iter().position(|u| u.0 == "\n").expect("ends in a newline");
        let para = &units[i..i + n];
        let lines = wrap(&para.iter().map(|u| u.0).collect::<String>(), w);
        let indent = para.iter().take_while(|u| u.0 == " ").count();
        let mut j = 0;
        for (r, line) in lines.iter().enumerate() {
            let (mut stops, mut rest, mut col) = (Vec::new(), line.as_str(), 0);
            if r == 0 {
                // wrap keeps half a row of indent at most: the rest share its last column
                let k = line.len() - line.trim_start_matches(' ').len();
                for (x, u) in para[..indent].iter().enumerate() {
                    stops.extend(u.1.map(|o| (o, x.min(k))));
                }
                (j, col, rest) = (indent, k, &line[k..]);
            }
            while let Some(u) = para.get(j) {
                let Some(more) = rest.strip_prefix(u.0) else { break };
                if i + j == glyph {
                    here = (rows.len(), col);
                }
                stops.extend(u.1.map(|o| (o, col)));
                (col, rest, j) = (col + u.0.width(), more, j + 1);
            }
            if r + 1 == lines.len() {
                stops.extend(units[i + n].1.map(|o| (o, col)));
            } else if para.get(j).is_some_and(|u| u.0 == " ") {
                // the space a word break dropped: a cursor on it ends this row
                stops.extend(para[j].1.map(|o| (o, col)));
                j += 1;
            }
            rows.push(stops);
        }
        i += n + 1;
    }
    (rows, here)
}

/// The offset at `col` of a row's `stops`. A column inside a wide symbol takes the symbol, and a short row
/// takes its end.
fn stop(stops: &[(usize, usize)], col: usize) -> Option<usize> {
    stops.iter().rev().find(|s| s.1 <= col).or(stops.first()).map(|s| s.0)
}

/// The cursor after Up or Down in a text box `w` columns wide: the same column
/// on the row above or below, as drawn. The first or last row keeps the cursor where it is.
pub fn vertical(text: &str, cur: usize, w: usize, up: bool) -> usize {
    let (rows, (row, col)) = laid(text, Some(cur), w);
    let to = if up { row.checked_sub(1) } else { Some(row + 1) };
    to.and_then(|t| stop(rows.get(t)?, col)).unwrap_or_else(|| boundary(text, cur))
}

/// The offset drawn at `row` and `col` of a text box `w` columns wide. Past the last row it is in the last one.
pub fn under(text: &str, cur: Option<usize>, w: usize, (row, col): (usize, usize)) -> usize {
    let (rows, here) = laid(text, cur, w);
    if let Some(cur) = cur.filter(|_| (row, col) == here) {
        return boundary(text, cur);
    }
    rows.get(row).or(rows.last()).and_then(|r| stop(r, col)).unwrap_or(0)
}

/// Where a box that takes text is in a [`Body`].
struct Typing {
    /// Which of the screen's boxes it is.
    i: usize,
    /// Its lines, in the head or in `lines`.
    rows: (usize, usize),
    head: bool,
    /// The first of its rows that is there.
    first: usize,
    /// Its first column, and how many it has.
    x: usize,
    w: usize,
}

impl Typing {
    fn new(i: usize, rows: (usize, usize), x: usize, w: usize) -> Self {
        Self {
            i,
            rows,
            head: false,
            first: 0,
            x,
            w,
        }
    }
}

struct Body {
    head: Vec<Line<'static>>,
    /// The note's rows at the head's top: they never scroll away.
    pin: usize,
    lines: Vec<Line<'static>>,
    /// `usize::MAX` pins the bottom.
    scroll: usize,
    /// The selected entry's lines, kept on screen over `scroll`.
    sel: Option<(usize, usize)>,
    /// The text cursor's line in an entry that can be taller than the body, kept on screen over `sel`.
    cursor: Option<usize>,
    /// The boxes that a click and a drag work in.
    typing: Vec<Typing>,
    /// Footer hints, `(key, verb)`, the most wanted first.
    footer: Vec<(String, String)>,
    /// Shows "N-M of T" when the lines do not fit.
    count: bool,
    /// A cut-off body ends in "… N more lines".
    more: bool,
    /// Where each line of the list of what changed under an answer starts, its heading first, and where the list
    /// ends. Empty with no list.
    list: Vec<usize>,
    /// The `lines` that give way where there are more than the room takes, the first range first: from its last row up,
    /// until so many are left. A range that keeps none goes as a whole. Each counts the rows as they are once those
    /// before it gave all they have.
    gives: Vec<(Range<usize>, usize)>,
    /// Line ranges a tap selects or picks.
    taps: Vec<((usize, usize), Tap)>,
    /// The same for a part of one line, by its columns.
    cells: Vec<Cell>,
}

/// A rect a tap lands on, recorded by [`render`] every frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub at: Rect,
    pub tap: Tap,
}

/// Under 28 columns the title's pane id is cut;
/// under 7 rows Explain's heading leaves no body row.
pub const MIN_W: u16 = 28;
pub const MIN_H: u16 = 7;

/// The tablet's buttons take rows of their own: under 12, a result and a question at
/// 28 columns keep under 2 body rows beside them. [`App::form`] gives a smaller window the small form.
pub const TABLET_MIN_W: u16 = 28;
pub const TABLET_MIN_H: u16 = 12;

pub fn too_small(area: Rect) -> bool {
    area.width < MIN_W || area.height < MIN_H
}

pub(crate) fn plain(s: impl Into<String>) -> Line<'static> {
    Line::from(s.into())
}

pub(crate) fn styled(s: impl Into<String>, st: Style) -> Line<'static> {
    Line::from(Span::styled(s.into(), st))
}

/// Tabs become 4 spaces first: a tab's width is the terminal's choice, and the
/// widget would count it as one column.
pub(crate) fn many(text: &str, w: usize, indent: &str, st: Style) -> Vec<Line<'static>> {
    wrap(&text.replace('\t', "    "), w.saturating_sub(indent.chars().count()))
        .into_iter()
        .map(|l| styled(format!("{indent}{l}"), st))
        .collect()
}

/// [`many`] for a text that is read by scrolling, wrapped once and not at each frame: it may be
/// megabytes.
fn read(app: &App, text: &str, w: usize, st: Style) -> Vec<Line<'static>> {
    let mut kept = app.wrapped.borrow_mut();
    if (kept.0, kept.1.as_str()) != (w, text) {
        *kept = (w, text.into(), wrap(&text.replace('\t', "    "), w));
    }
    kept.2.iter().map(|l| styled(l.clone(), st)).collect()
}

/// The most rows of a text that stands beside what the screen is for.
const OWN_ROWS: usize = 6;

/// What `/waiting` says with nobody in it.
const NOBODY: &str = "No agent asks or has failed. None has been quiet for 5 hours, or finished 5 hours ago without you seeing it.";

/// What stands of agent `p` under the list of `/waiting`, and which of the rows are its words.
fn about(p: &crate::data::Pane, now: u64, th: &Theme, w: usize) -> (Vec<Line<'static>>, Range<usize>) {
    let tells = crate::board::tells(p, now, w, th);
    let mut rows = vec![plain(""), tells.head];
    let from = rows.len();
    rows.extend(tells.text);
    let text = from..rows.len();
    if tells.needs.is_none() {
        cut_rows(&mut rows, text, OWN_ROWS, th, w);
    }
    let text = from..rows.len();
    rows.extend(tells.more);
    (rows, text)
}

/// Why nobody can say what the agents do.
fn unread(why: &str, th: &Theme, w: usize) -> Vec<Line<'static>> {
    many(&format!("{} {why}", th.g.error), w, "", Style::new().fg(th.needs))
}

/// Takes the last of the rows `at` out until `keep` are left, whose last one then ends in an ellipsis.
fn cut_rows(lines: &mut Vec<Line<'static>>, at: Range<usize>, keep: usize, th: &Theme, w: usize) {
    if at.len() <= keep {
        return;
    }
    let keep = at.start + keep;
    lines.drain(keep..at.end);
    let last = &mut lines[keep - 1];
    let t: String = last.spans.iter().map(|s| s.content.as_ref()).collect();
    let st = last.spans.first().map_or(last.style, |s| s.style);
    *last = Line::styled(th.g.trunc(&format!("{t} {}", th.g.ellipsis), w), st);
}

/// The person's words over a wait or a failure, the end of a long text only counted: what the screen
/// says of the call stays on it.
fn own(app: &App, g: &Glyphs, text: &str, w: usize, st: Style) -> Vec<Line<'static>> {
    let mut lines = read(app, text, w, st);
    if lines.len() > OWN_ROWS {
        let n = lines.len() - (OWN_ROWS - 1);
        lines.truncate(OWN_ROWS - 1);
        lines.push(styled(format!("  {} {n} more lines", g.ellipsis), st));
    }
    lines
}

/// [`many`] for text that may hold fenced code (#282): the rows are the same,
/// only a fenced block's tokens take a colour, so no width moves.
fn coded(th: &Theme, text: &str, w: usize, st: Style) -> Vec<Line<'static>> {
    if !text.contains("```") {
        return many(text, w, "", st);
    }
    highlight::fenced(text).iter().flat_map(|l| painted(th, l, w, "", st)).collect()
}

/// An answer's text (#1569): each [`highlight::split`] part that
/// [`highlight::flow_body`] names a flow is drawn by
/// [`flow::render`](super::flow::render) at the view's width and in the
/// theme's tier, its lines already fitted. Other code goes through [`coded`],
/// and the rest through [`unmarked`]. Only the Answer view calls this: a
/// Result's text is typed into the pane, so it stays as written.
fn answered(th: &Theme, text: &str, w: usize, st: Style) -> Vec<Line<'static>> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = vec![];
    for part in highlight::split(&lines) {
        if let Some(body) = highlight::flow_body(&part, &lines) {
            let drawn = super::flow::render(&body, w, &th.g);
            out.extend(drawn.into_iter().map(|l| styled(l, st)));
            continue;
        }
        match part {
            highlight::Part::Code(f) => {
                let shown = f.open..f.close.map_or(lines.len(), |c| c + 1);
                out.extend(coded(th, &lines[shown].join("\n"), w, st));
            }
            highlight::Part::Prose(r) => out.extend(lines[r].iter().flat_map(|l| pieces(&unmarked(th, l, st), w, "", st))),
        }
    }
    out
}

/// A line of an answer without the backticks around code, which gets a colour, and the `**` around bold words.
/// Nothing else is read as markdown, as `2**8`, `*args` or `src/**/x` with a mark gone says something else. A table's
/// row and an indented line of code stay whole.
fn unmarked<'a>(th: &Theme, line: &'a str, st: Style) -> Vec<(Style, &'a str)> {
    // with no colour the backticks say that it is code
    parts(line, th.sky != Color::Reset)
        .into_iter()
        .map(|(m, text)| {
            let now = if m.bold { st.add_modifier(Modifier::BOLD) } else { st };
            (if m.code { now.fg(th.sky) } else { now }, text)
        })
        .collect()
}

/// [`unmarked`] as plain text, for a line that has no room for styles.
pub(crate) fn unmark(line: &str) -> String {
    parts(line, true).into_iter().map(|(_, text)| text).collect()
}

/// What the marks around a part of a line said of it.
#[derive(Clone, Copy, Default)]
struct Mark {
    bold: bool,
    code: bool,
}

/// The parts of a line, for [`unmarked`]. The backticks go only with `ticks`.
fn parts(line: &str, ticks: bool) -> Vec<(Mark, &str)> {
    let text = line.trim_start();
    let item = text.starts_with(['-', '*', '+']) || text.starts_with(|c: char| c.is_ascii_digit());
    if text.starts_with('|') || (line.starts_with("    ") || line.starts_with('\t')) && !item {
        return vec![(Mark::default(), line)];
    }
    let (mut out, mut from, mut i, mut end) = (vec![], 0, 0, None);
    while i < line.len() {
        let now = Mark {
            bold: end.is_some(),
            code: false,
        };
        let n = marks(line, i);
        if end == Some(i) {
            out.push((now, &line[from..i]));
            (end, i) = (None, i + n);
            from = i;
        } else if let Some((c, sure)) = code_at(line, i) {
            if sure && ticks {
                out.push((now, &line[from..i]));
                out.push((Mark { code: true, ..now }, &line[c.clone()]));
                from = c.end + n;
            }
            i = c.end + n;
        } else if let Some(e) = bold_at(line, i).filter(|_| end.is_none()) {
            out.push((now, &line[from..i]));
            (end, i) = (Some(e), i + n);
            from = i;
        } else {
            i += n.max(line[i..].chars().next().map_or(1, char::len_utf8));
        }
    }
    out.push((Mark::default(), &line[from..]));
    out
}

/// How many backticks or stars stand at `i`, all the same.
fn marks(line: &str, i: usize) -> usize {
    let c = line.as_bytes()[i];
    let same = line.as_bytes()[i..].iter().take_while(|b| **b == c).count();
    if c == b'`' || c == b'*' { same } else { 0 }
}

/// A mark opens at the line's start and after these. So ``x=`date` `` keeps its backticks, and `2**8` its stars.
fn opens(before: &str) -> bool {
    before.chars().next_back().is_none_or(|c| c.is_whitespace() || "([{\"'".contains(c))
}

/// What is between the backticks at `i` and as many after it. No mark in there is read. True: it is code for sure,
/// and its backticks can go.
fn code_at(line: &str, i: usize) -> Option<(Range<usize>, bool)> {
    let n = marks(line, i);
    if !line[i..].starts_with('`') {
        return None;
    }
    let mut at = i + n;
    while let Some(k) = line[at..].find('`') {
        let to = at + k;
        let m = marks(line, to);
        if m == n {
            let code = &line[i + n..to];
            // one backtick and a blank, as in "a ` and a `b`", opens nothing
            let whole = !code.trim().is_empty() && (n > 1 || code.trim() == code);
            let sure = whole && (opens(&line[..i]) || line[..i].ends_with("**"));
            return Some((i + n..to, sure));
        }
        at = to + m;
    }
    None
}

/// Where the `**` stand that end the bold words begun by those at `i`. The first ones after it outside code count,
/// and only where both pairs are at the edge of words.
fn bold_at(line: &str, i: usize) -> Option<usize> {
    let first = |c: char| c.is_alphanumeric() || "`\"'(#".contains(c);
    let last = |c: char| c.is_alphanumeric() || "`\"').,:;!?%".contains(c);
    let after = |c: char| c.is_whitespace() || ")]}\"'.,:;!?".contains(c);
    let two = |at: usize| line[at..].starts_with("**") && marks(line, at) == 2;
    if !two(i) || !opens(&line[..i]) || !line[i + 2..].starts_with(first) {
        return None;
    }
    let mut at = i + 2;
    while at < line.len() {
        if let Some((c, _)) = code_at(line, at) {
            at = c.end + marks(line, at);
        } else if marks(line, at) > 1 && line[at..].starts_with('*') {
            let ends = two(at) && line[..at].ends_with(last) && line[at + 2..].chars().next().is_none_or(after);
            return ends.then_some(at);
        } else {
            at += line[at..].chars().next().map_or(1, char::len_utf8);
        }
    }
    None
}

/// A lexed step command, one source line per entry, each under `indent`.
fn command(th: &Theme, cmd: &str, lang: &str, w: usize, indent: &str, st: Style) -> Vec<Line<'static>> {
    let lines: Vec<&str> = cmd.split('\n').collect();
    highlight::highlight(lang, &lines)
        .iter()
        .flat_map(|l| painted(th, l, w, indent, st))
        .collect()
}

pub(crate) fn role_style(th: &Theme, r: Role, st: Style) -> Style {
    match r {
        Role::Prose => st,
        Role::Fence => st.fg(th.meta),
        Role::Plain => st.fg(th.code.text),
        Role::Keyword => st.fg(th.code.keyword),
        Role::Str => st.fg(th.code.string),
        Role::Number => st.fg(th.code.number),
        Role::Comment => st.fg(th.code.comment),
    }
}

/// One source line's spans laid onto [`wrap`]'s rows of it. The spans are of
/// the text as written, so the lexer sees a tab where the user typed one (a
/// `<<-` end word); each span's tabs become 4 spaces here, as [`many`] does.
/// wrap only drops spaces (at a break, and indentation past half the width),
/// so each row's chars are found in order in the source, its spaces skipped.
fn painted(th: &Theme, spans: &[(Role, &str)], w: usize, indent: &str, st: Style) -> Vec<Line<'static>> {
    let spans: Vec<(Style, &str)> = spans.iter().map(|(r, t)| (role_style(th, *r, st), *t)).collect();
    pieces(&spans, w, indent, st)
}

/// [`many`] for a line in parts, each with its style: the rows are those of the plain text.
fn pieces(spans: &[(Style, &str)], w: usize, indent: &str, st: Style) -> Vec<Line<'static>> {
    let spans: Vec<(Style, String)> = spans.iter().map(|(s, t)| (*s, t.replace('\t', "    "))).collect();
    let src: String = spans.iter().map(|s| s.1.as_str()).collect();
    let styles: Vec<Style> = spans.iter().flat_map(|(s, t)| std::iter::repeat_n(*s, t.len())).collect();
    let mut p = 0;
    let rows = wrap(&src, w.saturating_sub(indent.chars().count()));
    rows.into_iter()
        .map(|row| {
            let mut out: Vec<Span<'static>> = vec![];
            if !indent.is_empty() {
                out.push(Span::styled(indent.to_string(), st));
            }
            let mut run = (st, String::new());
            for c in row.chars() {
                while !src[p..].starts_with(c) && src[p..].starts_with(' ') {
                    p += 1;
                }
                let style = if src[p..].starts_with(c) {
                    p += c.len_utf8();
                    styles[p - c.len_utf8()]
                } else {
                    st
                };
                if style != run.0 && !run.1.is_empty() {
                    out.push(Span::styled(std::mem::take(&mut run.1), run.0));
                }
                run.0 = style;
                run.1.push(c);
            }
            if !run.1.is_empty() || out.is_empty() {
                out.push(Span::styled(run.1, run.0));
            }
            Line::from(out)
        })
        .collect()
}

/// A text box's lines with the cursor drawn in at `cur`, and the cursor's line.
/// The text may hold the cursor glyph itself, so those are counted past.
pub(crate) fn typed(g: &Glyphs, text: &str, cur: usize, w: usize, st: Style, cs: Style) -> (Vec<Line<'static>>, usize) {
    let c = boundary(text, cur);
    let mut before = text[..c].matches(g.cursor).count();
    let mut lines = many(&format!("{}{}{}", &text[..c], g.cursor, &text[c..]), w, "", st);
    let at = lines.iter().position(|l| {
        let n = l.to_string().matches(g.cursor).count();
        let here = n > before;
        before -= if here { 0 } else { n };
        here
    });
    let at = at.unwrap_or(lines.len() - 1);
    // the cursor gets a span of its own: a `|` typed in the ascii tier looks just like it
    let t = lines[at].to_string();
    if let Some((i, _)) = t.match_indices(g.cursor).nth(before) {
        let j = i + g.cursor.len();
        let spans = vec![
            Span::styled(t[..i].to_string(), st),
            Span::styled(g.cursor, cs),
            Span::styled(t[j..].to_string(), st),
        ];
        lines[at] = Line::from(spans);
    }
    (lines, at)
}

/// The text box's cursor: accent and reversed, so it is never read as a typed char.
pub(crate) fn cursor_style(th: &Theme) -> Style {
    Style::new().fg(th.accent).add_modifier(Modifier::REVERSED)
}

/// A picker's number keys, from its real count: none for no entries, and
/// the empty hint is dropped, so no key is shown that does nothing.
fn digits(n: usize) -> String {
    match n {
        0 => String::new(),
        1 => "1".into(),
        _ => format!("1-{}", n.min(9)),
    }
}

/// The hints that have a key and say what it does.
fn pills(xs: &[(&str, &str)]) -> Vec<(String, String)> {
    xs.iter()
        .filter(|(k, does)| !k.is_empty() && !does.is_empty())
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// An empty row under what the head has. The frame has the one under the title.
fn gap(b: &mut Body) {
    if !b.head.is_empty() {
        b.head.push(plain(""));
    }
}

/// Appends a tile, returning its line range for [`Body::sel`].
fn push_tile(b: &mut Body, rows: Vec<Line<'static>>) -> (usize, usize) {
    let at = b.lines.len();
    b.lines.extend(rows);
    (at, b.lines.len())
}

/// `rows` in a rounded box `w` wide: a tall tile, or a big button.
fn boxed(th: &Theme, sel: bool, rows: Vec<Line<'static>>, w: usize) -> Vec<Line<'static>> {
    let st = Style::new().fg(if sel { th.accent } else { th.label });
    let s = th.g.round;
    let bar = |c: &str| c.repeat(w.saturating_sub(2));
    let mut out = vec![styled(format!("{}{}{}", s.top_left, bar(s.horizontal_top), s.top_right), st)];
    for mut l in rows {
        let pad = " ".repeat(w.saturating_sub(l.width() + 4));
        l.spans.insert(0, Span::styled(format!("{} ", s.vertical_left), st));
        l.spans.push(Span::styled(format!("{pad} {}", s.vertical_right), st));
        out.push(l);
    }
    out.push(styled(
        format!("{}{}{}", s.bottom_left, bar(s.horizontal_bottom), s.bottom_right),
        st,
    ));
    out
}

/// A tappable entry: boxed when `tall`, its lines recorded for the hit map.
fn push_entry(b: &mut Body, th: &Theme, tall: bool, sel: bool, rows: Vec<Line<'static>>, w: usize, tap: Tap) -> (usize, usize) {
    let rows = if tall { boxed(th, sel, rows, w) } else { rows };
    let r = push_tile(b, rows);
    b.taps.push((r, tap));
    r
}

/// The footer's [`crate::chrome::chips`], for the bottom rows.
fn chips(th: &Theme, b: &Body, w: usize) -> (Vec<Line<'static>>, Vec<Hit>) {
    let (rows, taps) = crate::chrome::chips(th, &b.footer, w);
    let hit = |(at, key)| Hit { at, tap: Tap::Key(key) };
    (rows, taps.into_iter().map(hit).collect())
}

/// The key that deletes what is marked, clears the box with the cursor, which holds `text`, or brings back
/// what was deleted.
fn clears(app: &App, g: &Glyphs, text: Option<&str>) -> (&'static str, &'static str) {
    match text {
        _ if app.marked_text().is_some() => (g.key_bksp, "delete"),
        Some(_) if app.undoes() => ("^Z", "bring back"),
        Some(t) if !t.is_empty() => ("^U", "clear"),
        Some(_) if app.brings_back() => ("^Z", "bring back"),
        _ => ("", ""),
    }
}

/// The text of the one-line box with the cursor.
fn box_text(app: &App) -> Option<&str> {
    let b = app.boxes().filter(|_| !app.on_whom())?;
    Some(&b.all[b.on()?].text)
}

/// The footer of a screen with buttons (#3117): Enter first, then `keys` to move the light, then `own`.
fn row_hints(does: &str, keys: &str, own: &[(&str, &str)]) -> Vec<(String, String)> {
    let (first, last) = ([("Enter", does), (keys, "move")], [("?", "keys"), ("esc", "back")]);
    pills(&[&first, own, &last].concat())
}

/// How [`choices`] draws an entry.
#[derive(Clone, Copy, PartialEq)]
enum Row {
    /// In a box, for a finger, where a tap picks it.
    Box,
    /// The same with no box.
    Bare,
    /// One line at each size, which a finger misses. A tap on another row only lights it, and one on the lit row
    /// picks it.
    Line,
}

/// A list to pick from: each name, with its note beside it while that fits whole, else under it.
fn choices(b: &mut Body, th: &Theme, all: &[(&str, String)], sel: usize, w: usize, as_: Row) {
    let tall = as_ == Row::Box;
    let tw = if tall { w.saturating_sub(4) } else { w };
    let meta = Style::new().fg(th.meta);
    let noted = all.iter().filter(|x| !x.1.is_empty());
    let wide = noted.map(|x| x.0.width()).max().unwrap_or(0).min(tw.saturating_sub(2));
    for (i, (name, note)) in all.iter().enumerate() {
        let on = i == sel;
        let name = th.g.trunc(&format!(" {name:<wide$}"), tw.saturating_sub(1));
        let mut rows = vec![Line::from(vec![
            crate::chrome::lit(th, on),
            Span::styled(name, crate::chrome::name(th, on)),
        ])];
        if note.is_empty() {
            // the name says it all
        } else if rows[0].width() + 3 + note.width() <= tw {
            rows[0].spans.push(Span::styled(format!("   {note}"), meta));
        } else {
            rows.extend(many(note, tw, "    ", meta));
        }
        let tap = if on || as_ != Row::Line { Tap::Pick(i) } else { Tap::Select(i) };
        let r = push_entry(b, th, tall, on, rows, w, tap);
        if on {
            b.sel = Some(r);
        }
    }
}

/// The rows of the saved prompts. A tap on another row only lights it.
fn saved_rows(b: &mut Body, l: &List, th: &Theme, w: usize) {
    for (i, (line, row)) in l.lines(w, th).into_iter().enumerate() {
        b.lines.push(line);
        let Some(row) = row else { continue };
        let on = row == l.sel;
        b.taps.push(((i, i + 1), if on { Tap::Pick(row) } else { Tap::Select(row) }));
        if on {
            b.sel = Some((i, i + 1));
        }
    }
}

/// The columns of a box's label, and the least room for its text beside it.
const LABEL: usize = 14;
const VALUE: usize = 24;

/// `text` in the room a [`labeled`] tile gives it.
fn many_in(text: &str, st: Style) -> impl FnOnce(usize) -> Vec<Line<'static>> {
    move |w| many(text, w, "", st)
}

/// A tile with a label, and the rows that `text` makes for their width beside it, or under it with little room.
fn labeled(b: &mut Body, w: usize, (label, st): (&str, Style), text: impl FnOnce(usize) -> Vec<Line<'static>>) -> (usize, usize) {
    let beside = w >= LABEL + VALUE;
    let lead = if beside { LABEL } else { 2 };
    let mut rows = text(w.saturating_sub(lead));
    for (i, l) in rows.iter_mut().enumerate() {
        let head = if beside && i == 0 {
            format!("{label:<lead$}")
        } else {
            " ".repeat(lead)
        };
        l.spans.insert(0, Span::styled(head, st));
    }
    if !beside {
        rows.insert(0, styled(label.to_string(), st));
    }
    push_tile(b, rows)
}

/// The least room for the old words of a place beside its name, in columns.
const OLD_ROOM: usize = 24;

/// The text with its places, then what differs each time, the new wording and what was left out.
fn changes(b: &mut Body, app: &App, th: &Theme, plan: &Plan, sel: usize, w: usize) {
    let (g, meta, value) = (&th.g, Style::new().fg(th.meta), Style::new().fg(th.value));
    let heading = Style::new().fg(th.accent).add_modifier(Modifier::BOLD);
    b.lines = read(app, &plan.marked(g.place), w, value);
    b.lines.push(plain(""));
    if plan.edits.is_empty() {
        let none = if app.edits().is_some() {
            "It has no places, so it gives this same text every time."
        } else if plan.left.is_empty() {
            "Claude found nothing that changes from use to use. Saved, it gives this same text every time."
        } else {
            "No change of Claude's fits your text. Saved, it gives this same text every time."
        };
        b.lines.extend(many(none, w, "", value));
    }
    let count = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    let flat = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let name = |e: &Edit| spaced(&e.new);
    let places = plan.edits.iter().filter(|e| e.kind != Kind::Wording);
    let wide = places.clone().map(|e| name(e).width()).max().unwrap_or(0);
    let split = places.count();
    for (i, e) in plan.edits.iter().enumerate() {
        if i == 0 && split > 0 {
            b.lines.extend(many(
                &format!(
                    "Differs each time: {}",
                    count(plan.edits[..split].iter().filter(|e| e.on).count(), "place")
                ),
                w,
                "",
                heading,
            ));
        }
        if i == split {
            if i > 0 {
                b.lines.push(plain(""));
            }
            let n = count(plan.edits.len() - split, "change");
            let head = format!("New wording, {n}: read these, only you can tell if they are right");
            b.lines.extend(many(&head, w, "", heading));
        }
        let here = i == sel;
        let (mark, st) = match here {
            true => (g.active, Style::new().fg(th.accent).add_modifier(Modifier::BOLD)),
            false => (" ", if e.on { value } else { meta }),
        };
        let lead = |mut rows: Vec<Line<'static>>, head: &str| {
            if let Some(l) = rows.first_mut() {
                let text: String = l.spans.iter().map(|s| s.content.as_ref()).collect();
                *l = styled(format!("{head}{}", text.trim_start()), st);
            }
            rows
        };
        let rows = if e.kind == Kind::Wording {
            let old = flat(&e.old);
            let now = match flat(&e.new) {
                _ if !e.on && plan.clash(i).is_some() => "is taken back".to_string(),
                _ if !e.on => "stays".into(),
                n if n.is_empty() => "is gone".into(),
                n => format!("is now \"{n}\""),
            };
            let now = if e.typed.is_some() { format!("{now}, not finished") } else { now };
            let mut rows = lead(many(&format!("\"{old}\" {now}"), w, "  ", st), &format!("{mark} "));
            rows.extend(many(&e.why, w, "     ", meta));
            rows
        } else {
            let (was, old) = match (e.on, e.saved.is_some()) {
                (true, false) => ("was:", flat(&e.old)),
                (true, true) if e.first.is_empty() => ("starts empty", String::new()),
                (true, true) => ("starts with:", flat(&e.first)),
                (false, _) if plan.clash(i).is_some() => ("taken back:", flat(&e.old)),
                (false, true) => ("taken back, stays:", flat(&e.first)),
                (false, false) => ("taken back, stays:", flat(&e.old)),
            };
            let was = if e.typed.is_some() {
                format!("not finished, {was}")
            } else {
                was.into()
            };
            let named = name(e);
            let head = format!("{mark} {named}{}   {was} ", " ".repeat(wide.saturating_sub(named.width())));
            // whole, as a rule of the text can be in them: beside the name, or under it with little room
            let at = head.width();
            if at + OLD_ROOM <= w {
                lead(many(&old, w, &" ".repeat(at), st), &head)
            } else {
                let mut rows = lead(many(&named, w, "  ", st), &format!("{mark} "));
                rows.extend(many(&format!("{was} {old}"), w, "     ", st));
                rows
            }
        };
        let t = push_tile(b, rows);
        b.taps.push((t, Tap::Select(i)));
        if here {
            b.sel = Some(t);
        }
    }
    if !plan.left.is_empty() {
        b.lines.push(plain(""));
        let head = format!("Left out, {}: your words stay", count(plan.left.len(), "change"));
        b.lines.extend(many(&head, w, "", heading));
        for (i, (old, why)) in plan.left.iter().enumerate() {
            let mut rows = vec![styled(g.trunc(&format!("  \"{}\"", flat(old)), w), meta)];
            rows.extend(many(why, w, "     ", meta));
            let t = push_tile(b, rows);
            if sel == plan.edits.len() + i {
                b.sel = Some(t);
            }
        }
    }
}

/// `tall` boxes the tappable entries, three rows each, for tablet mode.
fn body(app: &App, th: &Theme, w: usize, tick: u64, tall: bool) -> Body {
    let g = &th.g;
    let meta = Style::new().fg(th.meta);
    let label = Style::new().fg(th.label);
    let bold = Style::new().add_modifier(Modifier::BOLD);
    let value = Style::new().fg(th.value);
    let heading = Style::new().fg(th.accent).add_modifier(Modifier::BOLD);
    let d = th.g.dot;
    let mut b = Body {
        head: vec![],
        pin: 0,
        lines: vec![],
        scroll: 0,
        sel: None,
        cursor: None,
        typing: vec![],
        footer: vec![],
        count: false,
        more: false,
        list: vec![],
        gives: vec![],
        taps: vec![],
        cells: vec![],
    };
    // a tall tile's text sits inside its box
    let tw = if tall { w.saturating_sub(4) } else { w };
    let asks = app.again();
    let note = app.note.as_ref().map(|n| (&n.level, &n.text));
    // a question's words are drawn from the question, so they are there as long as it is
    let asks = asks.map(|q| (th.g.needs, th.needs, &q.words));
    let said = asks.or(note.map(|(level, text)| match level {
        Level::Info => (th.g.idle, th.sky, text),
        Level::Warn => (th.g.warn, th.error, text),
        Level::Error => (th.g.error, th.needs, text),
    }));
    if let Some((g, fg, text)) = said {
        b.head.extend(many(&format!("{g} {text}"), w, "", Style::new().fg(fg)));
        b.pin = b.head.len();
    }
    let run = app.run.as_ref();
    let help = ("?", "keys");
    let does = app.enter_does();
    match &app.view {
        View::Compose => {
            let n = app.draft.chars().count();
            if n > DRAFT_COUNT {
                let fg = if n >= MAX_DRAFT { th.needs } else { th.meta };
                b.head.push(styled(format!("{n}/{MAX_DRAFT}"), Style::new().fg(fg)));
            }
            let at;
            // with another button lit the keys are not in the box
            let cursor = if app.lit == 0 && app.last.lit.is_none() {
                cursor_style(th)
            } else {
                meta
            };
            if app.draft.is_empty() {
                // drawn, never typed: the draft stays empty
                let hint = th.g.trunc("Type a prompt, / to ask cockpit", w.saturating_sub(1));
                (b.lines, at) = (vec![Line::from(vec![Span::styled(g.cursor, cursor), Span::styled(hint, meta)])], 0);
            } else if app.lists() {
                // the line stays over its list
                let (from, rows) = (b.head.len(), typed(g, &app.draft, app.cur, w, value, cursor).0);
                let on = (from, from + rows.len());
                b.typing.push(Typing {
                    head: true,
                    ..Typing::new(0, on, 0, w)
                });
                b.head.extend(rows);
                gap(&mut b);
                if let Some((sel, all)) = app.commands() {
                    let row = |r: &commands::Row| match r {
                        commands::Row::Command(c) => (c.name, c.what.to_string()),
                        commands::Row::AsIs => (AS_IS, String::new()),
                    };
                    choices(&mut b, th, &all.iter().map(row).collect::<Vec<_>>(), sel, w, Row::Line);
                } else if let Some(l) = &app.found {
                    saved_rows(&mut b, l, th, w);
                }
                b.count = true;
                b.footer = pills(&[
                    ("Enter", &does),
                    (g.key_updown, "move"),
                    clears(app, g, Some(&app.draft)),
                    ("F1", "keys"),
                    ("esc", esc_does(app)),
                ]);
                return b;
            } else {
                (b.lines, at) = typed(g, &app.draft, app.cur, w, value, cursor);
                b.typing.push(Typing::new(0, (0, b.lines.len()), 0, w));
            }
            // the window moves no more than the cursor makes it
            (b.scroll, b.sel) = (app.top.get(), Some((at, at + 1)));
            b.footer = pills(&[
                ("Enter", &does),
                clears(app, g, Some(&app.draft)),
                ("^J", "new line"),
                (g.key_tab, "next"),
                ("F1", "keys"),
                ("esc", esc_does(app)),
            ]);
        }
        View::Kinds { sel } => {
            let rows: Vec<_> = app.kinds().iter().map(|x| (x.name, x.note.to_string())).collect();
            choices(&mut b, th, &rows, *sel, w, if tall { Row::Box } else { Row::Bare });
            b.lines.push(plain(""));
            b.lines.extend(many(
                "This choice is for one text. The next one is the usual kind again.",
                w,
                "",
                meta,
            ));
            b.footer = pills(&[("Enter", "pick"), (g.key_updown, "move"), help, ("esc", "back")]);
        }
        View::Busy => {
            let reuse = app.reuse.as_ref().filter(|_| app.asks_reuse());
            let (model, words) = match (reuse, run) {
                (Some(r), _) => (app.reuse_model(), r.text.as_str()),
                (_, r) => r.map_or_else(Default::default, |r| (r.model.clone(), r.words())),
            };
            b.lines = own(app, g, words, w, value);
            let n = b.lines.len();
            b.lines.push(plain(""));
            // the empty row under them goes too
            b.gives = vec![(0..n, 1), (0..n.min(1) + 1, 0)];
            let does = match run.map(|r| &r.flow) {
                _ if reuse.is_some() => "reading your text",
                Some(f @ Flow::Write { .. }) if app.explores(f) => "reading the folder, then writing",
                Some(Flow::Write { .. }) => "writing",
                Some(Flow::Fix { .. }) => "fixing the spelling",
                Some(Flow::Ask(_)) => "reading the code",
                Some(f @ Flow::Explain) if app.explores(f) => "reading the folder",
                _ => "reading the screen",
            };
            let spin = g.spin[(tick as usize) % g.spin.len()];
            let mut line = format!("{spin} {} is {does}, {} s.", super::app::spelled(&model), tick / 10);
            if !app.timeout.is_zero() {
                line.push_str(&format!(" It stops by itself at {} s.", app.timeout.as_secs()));
            }
            b.lines.extend(many(&line, w, "", Style::new().fg(th.running)));
            b.more = true;
            b.footer = pills(&[help, ("esc", esc_does(app))]);
            if reuse.is_some() {
                b.lines.extend(many("Nothing is changed or saved yet.", w, "", meta));
                return b;
            }
            // one row, however long the model's argument is: the tool's name and the path's end stay
            if let Some(now) = app.busy_now() {
                b.lines.push(styled(g.trunc_middle(&now, w), meta));
            }
            // split as the envelope counted it (#964): a write's path is the screen's (#937),
            // and only a write sends the repo block. An Ask sends its code, never the
            // screen (#965): the envelope counts the code's keys where a write's block goes.
            let SentHidden { screen, repo, talk } = app.sent_hidden();
            let talk = match talk {
                0 => String::new(),
                n => format!(", {n} more in the conversation"),
            };
            let sent = match run.map(|r| &r.flow) {
                Some(Flow::Ask(a)) => {
                    let shown = a.shown.1.saturating_sub(a.shown.0) as usize + 1;
                    format!("code {shown} lines, {repo} hidden{talk}")
                }
                _ => {
                    // an Explain's count is its what-changed list's (#1633), a write's its repo block's
                    let place = if matches!(run.map(|r| &r.flow), Some(Flow::Explain)) {
                        "what changed"
                    } else {
                        "the repo block"
                    };
                    let block = match repo {
                        0 => String::new(),
                        n => format!(", {n} in {place}"),
                    };
                    format!("screen {} lines, {screen} hidden{talk}{block}", app.screen_lines())
                }
            };
            b.lines.extend(many(&format!("Sent: {sent}."), w, "", meta));
        }
        View::Question { sel, .. } => {
            let Some(r) = run else { return b };
            let guess = match r.ahead.len() {
                0 => "You decide".into(),
                _ => format!("You decide {}", r.left()),
            };
            let fixed = ["Something else: type it", &guess];
            let all = r.options.iter().map(|o| (o.label.as_str(), o.recommended));
            let rows: Vec<crate::chrome::Row> = all
                .chain(fixed.map(|x| (x, false)))
                .map(|(label, best)| crate::chrome::Row {
                    label: label.to_string(),
                    note: String::new(),
                    mark: " ".to_string(),
                    fact: best.then_some("Recommended"),
                    warning: None,
                    bar: vec![],
                    bar_full: 0,
                })
                .collect();
            // a tall option's box takes w - tw columns, as for every other tile
            // while the keys are on the pane's last lines no answer is lit
            let lit = if app.last.lit.is_some() { usize::MAX } else { *sel };
            let (head, options) = crate::chrome::question(th, &r.question, &rows, lit, w, tw);
            // in the body, not the head: a long question must not push the options off
            b.lines.extend(head);
            for (i, option) in options.into_iter().enumerate() {
                let t = push_entry(&mut b, th, tall, i == lit, option.lines, w, Tap::Pick(i));
                if i == *sel {
                    b.sel = Some(t);
                }
            }
            b.count = true;
            b.footer = pills(&[
                ("Enter", &does),
                (&digits(rows.len()), "pick"),
                (g.key_updown, "move"),
                help,
                ("esc", "back"),
            ]);
        }
        View::Input { kind, text, cur, back } => {
            let title = match kind {
                InputKind::Other => run.map_or_else(String::new, |r| r.question.clone()),
                // the first question of an ask names what it is about (#365)
                InputKind::FollowUp => match run.map(|r| (&r.flow, r.log.is_empty())) {
                    Some((Flow::Ask(a), true)) => format!("ask about {}", a.at),
                    _ => String::new(),
                },
                InputKind::Explain | InputKind::Change => String::new(),
            };
            if !title.is_empty() {
                b.head.extend(many(&title, w, "", label));
            }
            gap(&mut b);
            let at;
            (b.lines, at) = typed(g, text, *cur, w, value, cursor_style(th));
            (b.scroll, b.sel) = (app.top.get(), Some((at, at + 1)));
            b.typing.push(Typing::new(0, (0, b.lines.len()), 0, w));
            b.footer = pills(&[("Enter", &does), clears(app, g, Some(text)), ("F1", "keys"), ("esc", "back")]);
            // what is to change, the guesses in it first
            if *kind == InputKind::Change {
                let was = written(back);
                let guessed = assumed(&was).join("\n");
                b.scroll = 0;
                b.lines.push(plain(""));
                if !guessed.is_empty() {
                    b.lines.extend(many(&guessed, w, "", value));
                    b.lines.push(plain(""));
                }
                b.lines
                    .extend(read(app, was.trim_end().strip_suffix(&guessed).unwrap_or(&was), w, meta));
                b.more = true;
            }
        }
        View::Result { text, scroll, .. } => {
            if let Some(x) = app.line_warning(text) {
                b.head.extend(many(&tiered(g, &x), w, "", Style::new().fg(th.error)));
            }
            gap(&mut b);
            b.lines = coded(th, text, w, value);
            if app.fixed().is_some() {
                b.lines.push(plain(""));
                b.lines.extend(many("It gives this same text every time.", w, "", meta));
            }
            b.scroll = *scroll;
            b.count = true;
            b.footer = row_hints(&does, g.key_sides, &[(g.key_updown, "scroll")]);
        }
        View::Steps { items, sel, done, .. } => {
            if app.on_claude() {
                let run = "Run it yourself in a terminal: this pane runs Claude, not a shell.";
                b.head.extend(many(run, w, "", value));
            }
            gap(&mut b);
            for (i, s) in items.iter().enumerate() {
                let at = b.lines.len();
                let note = if s.note.is_empty() { "(run this)" } else { s.note.as_str() };
                let mut rows = crate::chrome::tile(th, i == *sel, i + 1, "", note, "", w);
                if done.get(i) == Some(&true) {
                    // the verb is known for the step this run resumed on; earlier ones only as done
                    let what = match app.last_step {
                        Some((at, "send")) if at == i => "sent",
                        Some((at, _)) if at == i => "inserted",
                        _ => "done",
                    };
                    let mark = format!("  {} {what}", th.g.done);
                    let last = rows.last_mut().expect("wrap returns a line");
                    if last.width() + mark.width() > w {
                        rows.push(plain("    "));
                    }
                    let last = rows.last_mut().expect("pushed above");
                    last.spans.push(Span::styled(mark, Style::new().fg(th.running)));
                }
                b.lines.extend(rows);
                if !s.cmd.is_empty() {
                    b.lines.extend(command(th, &s.cmd, &s.lang, w, "     $ ", value));
                }
                if let Some(x) = app.line_warning(&s.cmd) {
                    b.lines.extend(many(&tiered(g, &x), w, "     ", Style::new().fg(th.error)));
                }
                if i == *sel {
                    b.scroll = at.saturating_sub(2);
                    b.sel = Some((at, b.lines.len()));
                }
                b.taps.push(((at, b.lines.len()), Tap::Select(i)));
            }
            b.count = true;
            let ud = if items.len() > 1 { g.key_updown } else { "" };
            b.footer = row_hints(&does, g.key_sides, &[(ud, "pick a step")]);
        }
        View::More { sel, back } => {
            let name = |x: &Button<Do>| {
                if x.now.is_empty() {
                    x.name.into()
                } else {
                    format!("{}: {}", x.name, x.now)
                }
            };
            let all = app.more(back);
            let rows: Vec<(String, String)> = all.iter().map(|x| (g.words(&name(x)), g.words(&x.line))).collect();
            let rows: Vec<_> = rows.iter().map(|(n, l)| (n.as_str(), l.clone())).collect();
            choices(&mut b, th, &rows, *sel, w, if tall { Row::Box } else { Row::Bare });
            b.footer = row_hints(&does, g.key_updown, &[]);
        }
        View::Basket { sel } => {
            if app.basket.is_empty() {
                b.lines.push(styled(th.g.trunc("empty: the viewer's a adds a ref", w), meta));
            }
            for (i, r) in app.basket.iter().enumerate() {
                let rows = crate::chrome::tile(th, i == *sel, i + 1, "", &basket_row(app, r, i), "", tw);
                let t = push_entry(&mut b, th, tall, i == *sel, rows, w, Tap::Select(i));
                if i == *sel {
                    b.sel = Some(t);
                }
            }
            b.footer = if app.basket.is_empty() {
                pills(&[help, ("esc", "back")])
            } else {
                row_hints(&does, g.key_sides, &[(g.key_updown, "pick one")])
            };
        }
        View::Saved => {
            let Some(l) = &app.saved else { return b };
            let find = "Find: ";
            let ((text, cur), room) = (l.find(), w.saturating_sub(find.len()));
            let (mut rows, at) = typed(g, text, cur, room, value, cursor_style(th));
            let mut line = rows.swap_remove(at);
            line.spans.insert(0, Span::styled(find, label));
            gap(&mut b);
            let row = b.head.len();
            b.typing.push(Typing {
                head: true,
                first: at,
                ..Typing::new(0, (row, row + 1), find.len(), room)
            });
            b.head.extend([line, plain("")]);
            saved_rows(&mut b, l, th, w);
            b.count = true;
            b.footer = pills(&[
                ("Enter", &does),
                clears(app, g, None),
                (g.key_tab, "next"),
                (g.key_updown, "pick a prompt"),
                ("F1", "keys"),
                ("esc", "back"),
            ]);
        }
        View::Entry { scroll } => {
            let Some((_, text)) = app.saved.as_ref().and_then(List::reading) else {
                return b;
            };
            gap(&mut b);
            b.lines = read(app, &text, w, value);
            b.scroll = *scroll;
            b.count = true;
            b.footer = pills(&[("Enter", &does), (g.key_updown, "scroll"), help, ("esc", "back")]);
        }
        View::Doing => {
            gap(&mut b);
            match app
                .agents
                .as_ref()
                .and_then(Agents::told)
                .map(|t| t.as_ref().map(|ps| ps.iter().find(|p| p.id == app.pane)))
            {
                None => b.lines = many("Reading what the agent does.", w, "", meta),
                Some(Err(why)) => b.lines = unread(why, th, w),
                Some(Ok(None)) => b.lines = many("No agent runs in this pane any more.", w, "", value),
                Some(Ok(Some(p))) => {
                    let tells = crate::board::tells(p, crate::data::sessions::now(), w, th);
                    b.head.push(tells.head);
                    b.lines = tells.text;
                    let text = b.lines.len();
                    b.lines.extend(tells.more);
                    if !p.asked.is_empty() {
                        let at = b.lines.len();
                        b.lines.extend([plain(""), styled("You asked", meta)]);
                        b.lines.extend(own(app, g, &p.asked, w, value));
                        b.gives.push((at + 2..b.lines.len(), 1));
                        if tells.needs.is_some() {
                            b.gives.push((at..at + 3, 0));
                        }
                    }
                    // a long question leaves room for its choices
                    let asks = tells.needs.unwrap_or(0);
                    b.gives.extend([(0..asks, 2), (0..text - asks + asks.min(2), 1)]);
                }
            }
            b.footer = pills(&[("Enter", &does), help, ("esc", "back")]);
        }
        View::Waiting { sel } => {
            gap(&mut b);
            match (app.waits(), app.agents.as_ref().and_then(Agents::told)) {
                (_, Some(Err(why))) => b.lines = unread(why, th, w),
                (None, _) => b.lines = many("Reading which agents need you.", w, "", meta),
                (Some(l), _) if l.len() == 0 => b.lines = many(NOBODY, w, "", value),
                (Some(l), _) => {
                    b.lines = l.lines(*sel, w, th);
                    b.taps = (0..l.len())
                        .map(|i| ((i, i + 1), if i == *sel { Tap::Pick(i) } else { Tap::Select(i) }))
                        .collect();
                    b.sel = Some((*sel, sel + 1));
                    let now = crate::data::sessions::now();
                    let of = |i| match l.agent(i) {
                        Some(Ok(p)) => about(p, now, th, w),
                        _ => (vec![], 0..0),
                    };
                    let (rows, text) = of(*sel);
                    // the room of the longest one, so that no row moves when another one is lit
                    let most = (0..l.len()).map(|i| of(i).0.len()).max().unwrap_or(0);
                    let (at, n) = (l.len(), rows.len());
                    b.lines.extend(rows);
                    b.lines.resize(at + most, plain(""));
                    let left = n - text.len() + text.len().min(1);
                    // the empty rows give way first, then the words, then all of this, so the agents stay
                    b.gives = vec![(at + n..at + most, 0), (at + text.start..at + text.end, 1), (at..at + left, 0)];
                }
            }
            b.footer = match app.waits_on() {
                Some(_) => pills(&[("Enter", &does), (g.key_updown, "move"), help, ("esc", "back")]),
                None => pills(&[("Enter", &does), help, ("esc", "back")]),
            };
        }
        View::Reuse { sel, .. } => {
            let Some(plan) = app.reuse.as_ref().and_then(Reuse::plan) else {
                return b;
            };
            gap(&mut b);
            changes(&mut b, app, th, plan, *sel, w);
            b.count = true;
            let (ud, back) = match plan.edits.get(*sel) {
                Some(e) if !e.on => (g.key_updown, "put back in"),
                Some(_) => (g.key_updown, "take back"),
                None => ("", ""),
            };
            let space = if back.is_empty() { "" } else { "space" };
            b.footer = row_hints(&does, g.key_sides, &[(space, back), (ud, "pick a change")]);
        }
        View::Words { from, to, .. } => {
            let Some(plan) = app.reuse.as_ref().and_then(Reuse::plan) else {
                return b;
            };
            let p = Picks::new(plan, g.place);
            gap(&mut b);
            b.head.extend(many("Which words change from use to use?", w, "", label));
            gap(&mut b);
            let lit = Style::new().fg(th.accent).add_modifier(Modifier::BOLD | Modifier::REVERSED);
            let (lines, cells) = p.draw(&read(app, &p.shown, w, value), (*from, *to), value, lit);
            // both ends of a pick are on screen when there is room, the end the keys are on in any case
            let rows = |i: &usize| {
                let mut own = cells.iter().filter(|c| c.word == *i).map(|c| c.row);
                let first = own.next().unwrap_or(0);
                (first, own.next_back().unwrap_or(first))
            };
            let (one, other) = (rows(from), rows(to));
            b.sel = Some((one.0.min(other.0), one.1.max(other.1) + 1));
            b.cursor = Some(other.0);
            (b.lines, b.count) = (lines, true);
            b.cells.clone_from(&cells);
            *app.cells.borrow_mut() = cells;
            b.footer = row_hints(
                &does,
                "",
                &[
                    (&format!("{}{}", g.key_sides, g.key_updown), "move"),
                    ("Shift+arrows", "more words"),
                ],
            );
        }
        View::Delete { what, scroll, .. } => {
            gap(&mut b);
            let ask = match &what.key {
                Key::Template(id) => format!("Delete the template {}?", id.title()),
                Key::Entry(_) => "Delete this earlier prompt?".into(),
            };
            b.head.extend(many(&ask, w, "", heading));
            gap(&mut b);
            b.lines = read(app, &what.text, w, value);
            (b.scroll, b.count) = (*scroll, true);
            b.footer = row_hints(&does, g.key_sides, &[(g.key_updown, "scroll")]);
        }
        View::Taken { id, there, .. } => {
            let places = |n: usize| match n {
                0 => "no places".into(),
                1 => "1 place".into(),
                n => format!("{n} places"),
            };
            let old = Form::read(id, there).map_or("cannot be read".into(), |f| format!("has {}", places(f.rows().len())));
            let new = app.reuse.as_ref().and_then(Reuse::plan).map_or(0, |p| p.form().rows().len());
            gap(&mut b);
            b.lines = many(
                &format!("The saved {} {old}. The new one has {}.", id.name, places(new)),
                w,
                "",
                value,
            );
            b.footer = row_hints(&does, g.key_sides, &[]);
        }
        View::Change | View::Name => {
            let Some(all) = app.boxes() else { return b };
            gap(&mut b);
            if let Some(e) = app.reuse.as_ref().filter(|_| app.view == View::Change).and_then(Reuse::edit) {
                if e.saved.is_none() {
                    let old = e.old.split_whitespace().collect::<Vec<_>>().join(" ");
                    labeled(&mut b, w, ("Your words", label), many_in(&old, value));
                }
                if e.kind == Kind::Wording && !e.why.is_empty() {
                    labeled(&mut b, w, ("Why", label), many_in(&e.why, meta));
                }
            }
            for (i, l) in all.all.iter().enumerate() {
                let here = all.on() == Some(i);
                let st = if here { Style::new().fg(th.accent) } else { label };
                let from = b.lines.len();
                let mut at = 0;
                let t = labeled(&mut b, w, (&l.label, st), |w| {
                    if here && !app.on_whom() {
                        let (mut rows, row) = typed(g, &l.text, l.cur, w, value, cursor_style(th));
                        at = row;
                        if l.text.is_empty() && l.hint.width() + 2 <= w {
                            rows[0].spans.push(Span::styled(format!(" {}", l.hint), meta));
                        }
                        return rows;
                    }
                    if l.text.is_empty() {
                        return many(&format!("({})", l.hint), w, "", meta);
                    }
                    many(&l.text, w, "", if here { value.add_modifier(Modifier::BOLD) } else { value })
                });
                b.taps.push((t, Tap::Select(i)));
                let beside = w >= LABEL + VALUE;
                let (lead, under) = if beside { (LABEL, 0) } else { (2, 1) };
                if !app.is_whom(i) {
                    b.typing.push(Typing::new(i, (t.0 + under, t.1), lead, w.saturating_sub(lead)));
                }
                if here {
                    b.sel = Some(t);
                    b.cursor = Some(from + at + under);
                }
            }
            let switch = if app.on_whom() { "space" } else { "" };
            b.footer = pills(&[
                ("Enter", &does),
                clears(app, g, box_text(app)),
                (g.key_tab, "next"),
                (switch, "switch"),
                ("F1", "keys"),
                ("esc", "back"),
            ]);
        }
        View::Fill => {
            let Some(f) = &app.fill else { return b };
            let text = f.text();
            if let Some(x) = app.line_warning(&text) {
                b.head.extend(many(&tiered(g, &x), w, "", Style::new().fg(th.error)));
            }
            if !f.about().is_empty() {
                b.head.push(styled(th.g.trunc(f.about(), w), meta));
            }
            gap(&mut b);
            let (now, no_folder) = (app.here(), app.pane_folder().err());
            let from: Vec<_> = (0..f.rows().len()).map(|i| f.source(i, &now)).collect();
            let ask = f.boxes.all.iter().map(|l| l.label.width()).max().unwrap_or(0) + 2;
            let src = from.iter().map(|s| s.width()).max().unwrap_or(0) + 2;
            // three columns, or the answer under its question with little room
            let beside = w >= ask + VALUE + src;
            // on a wide window the marks stay near the answers
            let room = if beside { (w - ask - src).min(60) } else { w };
            for (i, l) in f.boxes.all.iter().enumerate() {
                let here = f.boxes.on() == Some(i);
                let st = if here { Style::new().fg(th.accent) } else { label };
                let (mut rows, mut at) = if here {
                    typed(g, &l.text, l.cur, room, value, cursor_style(th))
                } else {
                    (many(&l.text, room, "", value), 0)
                };
                let (long, mut under) = (rows.len(), 0);
                if beside {
                    for (n, r) in rows.iter_mut().enumerate() {
                        let asks = if n == 0 { l.label.as_str() } else { "" };
                        let gap = " ".repeat(ask - asks.width());
                        r.spans.insert(0, Span::styled(format!("{asks}{gap}"), st));
                    }
                    let gap = (ask + room + 2).saturating_sub(rows[0].width());
                    rows[0].push_span(Span::styled(format!("{}{}", " ".repeat(gap), from[i]), meta));
                } else {
                    let asks = many(&format!("{} {d} {}", l.label, from[i]), w, "", st);
                    under = asks.len();
                    at += under;
                    rows.splice(0..0, asks);
                }
                if let Some(why) = no_folder.as_ref().filter(|_| f.no_folder(i)) {
                    rows.extend(many(why, w, "  ", meta));
                }
                if here {
                    b.cursor = Some(b.lines.len() + at);
                }
                let t = push_tile(&mut b, rows);
                b.taps.push((t, Tap::Select(i)));
                let text = (t.0 + under, t.0 + under + long);
                b.typing.push(Typing::new(i, text, if beside { ask } else { 0 }, room));
                if here {
                    b.sel = Some(t);
                }
                if !beside {
                    b.lines.push(plain(""));
                }
            }
            if beside {
                b.lines.push(plain(""));
            }
            b.lines.push(styled(super::saved::PROMPT, heading));
            b.lines.extend(many(&text, w, "  ", value));
            b.count = true;
            b.footer = pills(&[
                ("Enter", &does),
                clears(app, g, box_text(app)),
                (g.key_tab, "next"),
                ("PgUp PgDn", "scroll"),
                ("F1", "keys"),
                ("esc", "back"),
            ]);
        }
        View::ExplainAsk { sel } => {
            let what = match app.session {
                Some(s) => format!("Claude Code here {}", s.text()),
                None => format!("{} {d} {}", app.cap.name, app.cap.cmd),
            };
            b.head.extend(many(&what, w, "", meta));
            gap(&mut b);
            for (i, shown) in QUICK.iter().map(|q| q.0).chain([OWN_WORDS]).enumerate() {
                let rows = crate::chrome::tile(th, i == *sel, i + 1, "", shown, "", tw);
                let t = push_entry(&mut b, th, tall, i == *sel, rows, w, Tap::Pick(i));
                if i == *sel {
                    b.sel = Some(t);
                }
            }
            let n = digits(QUICK.len() + 1);
            b.footer = pills(&[("Enter", "ask"), (&n, "pick"), help, ("esc", "back")]);
        }
        View::Answer { scroll } => {
            let Some(r) = run else { return b };
            // drawn from the collector's own lines, never the model's (#1000)
            let mut list = app.changes_shown();
            let mut listed = |b: &mut Body| {
                let Some((head, lines)) = list.take() else { return };
                b.list.push(b.lines.len());
                b.lines.extend(many(&head, w, "", label));
                for l in &lines {
                    b.list.push(b.lines.len());
                    b.lines.extend(many(l, w, "  ", meta));
                }
                b.list.push(b.lines.len());
                b.lines.push(plain(""));
            };
            for (i, (you, t)) in r.log.iter().enumerate() {
                if *you {
                    b.lines.extend(many(&format!("you: {t}"), w, "", label));
                } else {
                    b.lines.extend(answered(th, t, w, value));
                }
                b.lines.push(plain(""));
                // the list came with the first question, so a later answer stands under it
                if !you && i + 1 < r.log.len() {
                    listed(&mut b);
                }
            }
            if let Some(p) = &r.ready {
                b.lines.push(styled("A prompt you can use", heading));
                b.lines.extend(many(p, w, "  ", Style::new().fg(th.running)));
                b.lines.push(plain(""));
            }
            if let Some(read) = &r.read {
                b.lines.extend(many(read, w, "", meta));
                b.lines.push(plain(""));
            }
            listed(&mut b);
            b.lines.pop();
            b.footer = row_hints(&does, g.key_sides, &[(g.key_updown, "scroll")]);
            b.scroll = *scroll;
            b.count = true;
        }
        View::Ask { what, scroll, .. } => {
            let text = match what {
                Asked::Goes(text) | Asked::Lines { text, .. } => text.clone(),
                Asked::Words => app.draft.clone(),
                Asked::NoRefs => {
                    let rows: Vec<_> = app.basket.iter().enumerate().map(|(i, r)| basket_row(app, r, i)).collect();
                    rows.join("\n")
                }
                Asked::Refused { text, .. } => text.clone().unwrap_or_default(),
                Asked::Anyway { text, .. } => text.clone(),
            };
            if let Asked::Refused { lines, .. } = what {
                for l in lines {
                    b.lines.extend(many(l, w, "", bold));
                }
                b.lines.push(plain(""));
            }
            gap(&mut b);
            b.lines.extend(many(&text, w, "  ", value));
            b.scroll = *scroll;
            b.count = true;
            b.more = true;
            b.footer = row_hints(&does, g.key_sides, &[(g.key_updown, "scroll")]);
        }
        View::Error { line, hint, .. } => {
            b.lines = many(&format!("{} {line}", g.error), w, "", Style::new().fg(th.needs));
            if let Some(h) = hint {
                b.lines.extend(many(h, w, "", value));
            }
            b.lines.push(plain(""));
            b.lines.extend(own(app, g, run.map_or("", |r| r.words()), w, meta));
            b.more = true;
            b.footer = row_hints(&does, g.key_sides, &[]);
        }
    }
    b
}

/// What a write of this kind makes, after "write".
fn what(out: OutType) -> &'static str {
    KINDS.iter().find(|k| k.out == out).map_or("", |k| k.what)
}

/// The title of the view: its name, and a short fact or the pane it is for.
pub(super) fn title(app: &App, th: &Theme) -> (String, String) {
    if app.help.is_some() {
        return ("Keys".into(), String::new());
    }
    let (name, fact) = heads(app, th);
    let fact = fact.unwrap_or_else(|| whom(app));
    let name = if app.closed { format!("Closed {} {name}", th.g.dot) } else { name };
    (name, fact)
}

/// The pane by its name alone, or by its title when it has none.
fn pane(app: &App) -> &str {
    let label = app.cap.label.as_ref();
    label.map_or("this pane", |l| if l.role.is_empty() { &l.title } else { &l.role })
}

/// The pane by its label, never its id (#1407).
fn whom(app: &App) -> String {
    // in a shell a text that is sent runs, so the title says what runs there
    let runs = if app.on_claude() {
        String::new()
    } else {
        format!(" ({})", app.cap.cmd)
    };
    format!("for {}{runs}", pane(app))
}

/// A view's name and its fact, None for the pane.
fn heads(app: &App, th: &Theme) -> (String, Option<String>) {
    let s = |name: &str, fact: &str| (name.to_string(), Some(fact.to_string()));
    let edits = app.edits().map(|id| id.name.as_str());
    let form = |fact: &str| s(edits.unwrap_or("Make it reusable"), fact);
    let name = match &app.view {
        View::Compose if app.asks_cockpit() => "Ask cockpit",
        View::Compose => return (format!("Write {}", what(app.out)), None),
        View::Kinds { .. } => "What to write",
        View::Input { kind, .. } => match kind {
            InputKind::Change => "What should change?",
            InputKind::Other => "Your answer",
            InputKind::Explain => "What do you want to know?",
            InputKind::FollowUp => "Your question",
        },
        View::ExplainAsk { .. } => "What do you want to know?",
        View::Answer { .. } => "Answer",
        View::Basket { .. } => {
            let n = app.basket.len();
            return s("Prompt basket", &format!("{n} ref{}", if n == 1 { "" } else { "s" }));
        }
        View::More { back, .. } if matches!(**back, View::Steps { .. }) => "More for this step",
        View::More { back, .. } if **back == View::Compose => "More for what you write",
        View::More { .. } => "More for this text",
        View::Busy if app.asks_reuse() => return s("Make it reusable", "Claude is looking for what changes"),
        // the name in the title is the file's, also when another one is typed
        View::Busy => match app.run.as_ref().map(|r| &r.flow) {
            Some(Flow::Write { out, .. }) => return (format!("Writing {}", what(*out)), None),
            Some(Flow::Fix { .. }) => "Fixing your spelling",
            Some(Flow::Ask(_)) => "Reading the code",
            Some(f) if app.explores(f) => "Reading the folder",
            _ => "Reading the screen",
        },
        View::Question { .. } => {
            let Some(r) = app.run.as_ref() else {
                return ("Claude asks".into(), None);
            };
            let at = r.rounds - r.ahead.len().min(r.rounds);
            return s("Claude asks", &format!("{at} of at most {}", r.max));
        }
        View::Error { cure: Cure::Elsewhere, .. } => "No call was made",
        View::Error { .. } if app.run.as_ref().is_some_and(|r| r.flow.is_qa()) => "No answer",
        View::Error { .. } => return s("No answer", "your words are kept"),
        View::Reuse { .. } if edits.is_some() => return form("change the template"),
        View::Change if edits.is_some() => return form("one place"),
        View::Name if edits.is_some() => return form("save it"),
        View::Taken { id, .. } if app.edits() == Some(id) => return form("changed meanwhile"),
        View::Reuse { .. } if app.reuse.as_ref().is_some_and(Reuse::changes) => return form("check the changes"),
        View::Reuse { .. } => return form("nothing to fill in"),
        View::Change => return form("one change"),
        View::Name => return form("name it"),
        View::Words { .. } => return form("add a place"),
        View::Taken { id, .. } => return s("Make it reusable", &format!("{} is there already", id.name)),
        View::Fill => {
            let Some(f) = app.fill.as_ref() else {
                return ("Fill it in".into(), None);
            };
            let n = f.rows().len();
            let fact = format!("fill in {n} answer{}", if n == 1 { "" } else { "s" });
            return s(&f.id().name, &fact);
        }
        View::Ask { what, .. } => match what {
            Asked::Goes(_) => "Your text",
            Asked::Lines { send: true, .. } => return s("Send it", &format!("to {}?", app.cap.cmd)),
            Asked::Lines { .. } => return s("Put it in", &format!("{}?", app.cap.cmd)),
            Asked::Refused { .. } | Asked::Anyway { .. } => return s("Not sent", "your text is kept"),
            Asked::Words => "Your words",
            Asked::NoRefs => "File references",
        },
        View::Delete { what, .. } => {
            let name = match &what.key {
                Key::Template(id) => &id.name,
                Key::Entry(_) => "Earlier prompt",
            };
            return s(name, "delete it?");
        }
        View::Saved => "Saved prompts",
        View::Doing => return s(&format!("What {} does", th.g.trunc(pane(app), NAME_MAX)), ""),
        View::Waiting { .. } => {
            let title = match app.waits().map(Waiting::count) {
                None => "Who needs you".into(),
                Some(0) => "No agent needs you".into(),
                Some(1) => "1 agent needs you".into(),
                Some(n) => format!("{n} agents need you"),
            };
            return s(&title, "");
        }
        View::Entry { .. } => {
            let from = app.saved.as_ref().and_then(|l| l.reading()).map(|e| e.0.to_string());
            return ("What you asked".into(), from);
        }
        View::Result { label, .. } if app.fixed().is_some() => return s(label, "a template with no places"),
        View::Result { label, .. } | View::Steps { label, .. } if app.picked() => return s(label, "you picked this kind"),
        View::Result { label, .. } | View::Steps { label, .. } => match &app.entry {
            Some((_, _, Some(from))) if app.run.is_none() => {
                return s(label, &format!("from {}, {}", th.g.trunc(from, NAME_MAX), whom(app)));
            }
            _ => label,
        },
    };
    (name.into(), None)
}

/// What esc does on the view, in the key line's word. Over the view may lie the pane's last lines, which it closes
/// first.
fn esc_does(app: &App) -> &'static str {
    match app.view {
        _ if app.last.size() == Size::Alone => "back",
        View::Compose if app.compose_back.is_none() && !app.lists() => "close",
        View::Busy => "cancel",
        _ => "back",
    }
}

/// What esc on `v` goes back to, in the words the `?` overlay uses.
pub(super) fn named(v: Option<&View>) -> &'static str {
    match v {
        None | Some(View::Compose) => "the box",
        Some(View::Question { .. }) => "the question",
        Some(View::Result { .. }) => "the result",
        Some(View::Steps { .. }) => "the steps",
        Some(View::ExplainAsk { .. }) => "the questions",
        Some(View::Saved) => "the saved prompts",
        Some(View::Answer { .. }) => "the answer",
        Some(View::Input { .. }) => "your line",
        _ => "the last screen",
    }
}

/// Every key of the view on screen, `(keys, what)`, for the `?` overlay. Each
/// esc row names where it goes, so the way back to the box reads off the chain.
pub fn keys(app: &App, g: &Glyphs) -> Vec<(String, String)> {
    let s = |k: &str, v: &str| (k.to_string(), v.to_string());
    let left = format!("back to the {}", app.leave_to());
    let row = [
        s(&format!("{} {}", g.key_tab, g.key_right), "the next button"),
        s(&format!("{} {}", g.key_backtab, g.key_left), "the button before"),
        s("Enter", "do what the lit button says, not in the first 0.75 seconds"),
    ];
    let ud = format!("{} j k", g.key_updown);
    let (ret, bksp) = ("Enter", g.key_bksp);
    let lr = format!("{} {}", g.key_left, g.key_right);
    let move_ = s(&ud, "move");
    let quit = s("^C", "close the panel");
    let help = s("? F1", "this help");
    let scroll = s("PgUp PgDn", "scroll a page");
    let all = match &app.view {
        View::Compose if app.lists() => vec![
            s(ret, "press the lit button, which runs the lit row"),
            s(g.key_updown, "the row above, below"),
            s("a tap", "lights a row, one more runs it"),
            s(
                "a letter",
                if app.found.is_some() {
                    "only the prompts with these words"
                } else {
                    "only the commands that begin so"
                },
            ),
            s("a blank", "before the / makes the line text"),
            s("^U", "clear the line"),
            s("F1", "this help"),
            s("esc", "back to the box"),
            quit,
        ],
        View::Compose => compose_help(app, g, ret, bksp, &lr),
        View::Kinds { .. } => vec![
            s(&format!("{} {}", g.key_updown, g.key_tab), "move"),
            s(ret, "write this kind, for one text"),
            help,
            s("esc", "back to the box, the kind as it was"),
            s("^C", "close the panel; what you typed is kept"),
        ],
        View::Busy => vec![
            row[0].clone(),
            row[2].clone(),
            help,
            s("esc", &format!("cancel, back to {}", named(app.busy_back.as_ref()))),
            s("^C", "cancel and close the panel"),
        ],
        View::Question { .. } => vec![
            move_,
            s(ret, "answer the selected option"),
            s(&digits(app.run.as_ref().map_or(0, |r| r.options.len() + 2)), "answer by number"),
            s("PgUp PgDn", "scroll the question"),
            help,
            s("esc", if app.asked_before() { "the question before" } else { &left }),
            quit,
        ],
        View::Input { back, .. } => vec![
            s(ret, "press the button"),
            s(&format!("{bksp} ^W ^U"), "delete a char, a word, all of it"),
            s("a drag", "marks: a key deletes that or writes over it"),
            s("^Z", "bring back what ^U or a mark deleted"),
            s(&lr, &format!("move; ^{} ^{} by a word", g.key_left, g.key_right)),
            s("Home End", "line start, end; ^A ^E too"),
            s("Del", "delete the char after"),
            s("F1", "this help"),
            s("esc", &format!("back to {}, your words stay in the box", named(Some(back)))),
            s("^C", "close the panel"),
        ],
        View::Result { .. } => vec![
            row[0].clone(),
            row[1].clone(),
            row[2].clone(),
            s(&ud, "scroll"),
            scroll,
            help,
            s("esc", &left),
            quit,
        ],
        View::Words { .. } => vec![
            s(&format!("{lr} {}", g.key_updown), "the next word, or the row above or below"),
            s("Shift+arrows", "take more words, or fewer"),
            s("PgUp PgDn", "move a page"),
            row[2].clone(),
            help,
            s("esc", "back, with nothing picked"),
            s("^C", "close the panel; the changes are kept"),
        ],
        View::Delete { .. } => vec![
            row[0].clone(),
            row[1].clone(),
            row[2].clone(),
            s(&ud, "scroll"),
            scroll,
            help,
            s("esc", "back, nothing is deleted"),
            quit,
        ],
        View::Taken { .. } => vec![
            row[0].clone(),
            row[1].clone(),
            row[2].clone(),
            help,
            s("esc", "back to the name"),
            s("^C", "close the panel; the changes and the name are kept"),
        ],
        View::Steps { items, .. } => vec![
            s(&ud, "pick a step"),
            s(&digits(items.len()), "pick a step by number"),
            row[0].clone(),
            row[1].clone(),
            row[2].clone(),
            help,
            s("esc", &left),
            quit,
        ],
        View::Reuse { .. } => vec![
            row[0].clone(),
            row[1].clone(),
            row[2].clone(),
            s(&ud, "pick a change"),
            s("space", "take the change back, or put it in again"),
            s("^Z", "open the change with the words you left in it"),
            scroll,
            help,
            s(
                "esc",
                if app.edits().is_some() {
                    "back to the saved prompts, your changes are kept"
                } else {
                    "back to the text, the changes are kept"
                },
            ),
            s("^C", "close the panel; the changes are kept"),
        ],
        View::Fill | View::Change | View::Name => {
            let mut all = vec![
                s(
                    &format!("{} {}", g.key_tab, g.key_updown),
                    "the next box or button, or the one before",
                ),
                row[2].clone(),
                s(&format!("{bksp} ^W ^U"), "delete a char, a word, all of it"),
                s("a drag", "marks: a key deletes that or writes over it"),
                s("^Z", "bring back what ^U or a mark deleted"),
                s(&lr, &format!("move; ^{} ^{} by a word", g.key_left, g.key_right)),
                scroll,
                s("F1", "this help"),
                s(
                    "esc",
                    if app.view == View::Fill {
                        "back to the saved prompts, your answers are kept"
                    } else {
                        "back to the changes, what you typed is kept"
                    },
                ),
                s("^C", "close the panel; what you typed is kept"),
            ];
            if app.view == View::Name {
                all.insert(1, s("space", "on \"For\": every project, or only this pane's"));
            }
            all
        }
        View::More { .. } => vec![
            s(&format!("{} {}", g.key_updown, g.key_tab), "move"),
            row[2].clone(),
            help,
            s("esc", "back to the text"),
            quit,
        ],
        View::Basket { .. } => vec![
            move_,
            row[0].clone(),
            row[1].clone(),
            row[2].clone(),
            help,
            s("esc", "back to the box"),
            quit,
        ],
        View::Saved => vec![
            s("a letter", "find: any text of a template or an earlier prompt"),
            s(&format!("{bksp} ^W ^U"), "delete a char, a word, all of it"),
            s("a drag", "marks: a key deletes that or writes over it"),
            s(g.key_updown, "pick a prompt"),
            s("PgUp PgDn", "move a page; Home End to the first, the last"),
            row[0].clone(),
            row[1].clone(),
            row[2].clone(),
            s("F1", "this help"),
            s("esc", "back to the box"),
            s("^C", "close the panel"),
        ],
        View::Entry { .. } => vec![
            s(ret, "open it, to put in the pane, send, copy or edit"),
            s(&ud, "scroll"),
            scroll,
            help,
            s("esc", "back to the saved prompts"),
            quit,
        ],
        View::Doing => vec![s("Enter esc", "back to the box"), help, quit],
        View::Waiting { .. } => vec![
            move_,
            s(ret, "go to this agent, which closes the panel"),
            help,
            s("esc", "back to the box"),
            quit,
        ],
        View::ExplainAsk { .. } => vec![
            move_,
            s(ret, "ask the selected question"),
            s(&digits(QUICK.len() + 1), "ask by number, 5 in your words"),
            help,
            s("esc", "back to the box"),
            quit,
        ],
        View::Answer { .. } => vec![
            row[0].clone(),
            row[1].clone(),
            row[2].clone(),
            s(&ud, "scroll"),
            scroll,
            help,
            s(
                "esc",
                if app.asked.is_some() {
                    "back to the box, where \"Last answer\" in More opens it again"
                } else {
                    "back to the box, where \"Last answer\" opens it again"
                },
            ),
            s("^C", "close the panel"),
        ],
        View::Ask { back, .. } => vec![
            row[0].clone(),
            row[1].clone(),
            row[2].clone(),
            s(&ud, "scroll"),
            scroll,
            help,
            s("esc", &format!("back to {}, nothing is sent", named(Some(back)))),
            s("^C", "close the panel"),
        ],
        View::Error { .. } => vec![
            row[0].clone(),
            row[1].clone(),
            row[2].clone(),
            help,
            s("esc", &format!("back to {}", named(app.busy_back.as_ref()))),
            quit,
        ],
    };
    all.into_iter().filter(|(k, _)| !k.is_empty()).collect()
}

/// The `?` overlay over the whole panel. Returns the count of its lines and the rows shown, for
/// [`App::fit`] to clamp the scroll by.
fn overlay(f: &mut Frame, area: Rect, app: &App, th: &Theme, top: usize) -> (usize, usize) {
    let (total, rows, _) = crate::chrome::help(f, area, th, &help_rows(app, th, crate::chrome::help_text(area).width.into()), top);
    (total, rows)
}

fn help_rows(app: &App, th: &Theme, w: usize) -> Vec<(String, String)> {
    if app.last.size() == Size::Alone {
        let row = |k: &str, does: &str| (k.to_string(), does.to_string());
        return vec![
            row("Enter esc", &app.last_back().to_lowercase()),
            row(&format!("{} PgUp PgDn", th.g.key_updown), "scroll the lines"),
            row("^C", "close the panel; what you typed is kept"),
        ];
    }
    let mut all = keys(app, &th.g);
    if !app.last.at.get().is_empty() {
        all.push(("^O".into(), "open or hide the last lines of the pane".into()));
        all.push(("PgUp PgDn".into(), "scroll them, with their row lit".into()));
    }
    all.push(("Shift+drag".into(), "the terminal's own marks, to copy a part of a row".into()));
    // what the short line under the buttons says, in whole
    let on = app.rows().and_then(|(sel, all)| all.into_iter().nth(sel)).or_else(|| app.on_lit());
    if let Some(whole) = on.map(|b| b.whole).filter(|t| !t.is_empty() && app.last.lit.is_none()) {
        let kw = all.iter().map(|(k, _)| k.width()).max().unwrap_or(0);
        all.extend(["", "What this sends"].map(|l| (String::new(), l.into())));
        all.extend(wrap(&whole, w.saturating_sub(kw + 2)).into_iter().map(|l| (" ".into(), l)));
    }
    all
}

/// A view as it is at a width, before anything is known of the window's rows. [`render`] puts it into the window.
struct Page {
    body: Body,
    /// The tablet's bottom rows.
    chips: (Vec<Line<'static>>, Vec<Hit>),
    /// The question over the buttons.
    asks: Vec<Line<'static>>,
    buttons: Vec<Button<Do>>,
    row: buttons::Row,
}

/// `tall` is [`body`]'s.
fn measure(app: &App, th: &Theme, w: usize, tick: u64, tall: bool) -> Page {
    let body = body(app, th, w, tick, tall);
    let mut buttons = app.buttons(&app.view);
    let bold = Style::new().add_modifier(Modifier::BOLD);
    let row = buttons::measure(th, &buttons, w, app.tablet);
    // with no button lit the line under them is the first one's
    if let (Some(line), Some(b)) = (app.last.line(), buttons.first_mut()) {
        (b.line, b.twice) = (line.into(), false);
    }
    Page {
        chips: if app.tablet { chips(th, &body, w) } else { (vec![], vec![]) },
        asks: app.question().map_or(vec![], |q| many(&q, w, "", bold)),
        row,
        buttons,
        body,
    }
}

impl Page {
    /// The rows of the text.
    fn text(&self) -> usize {
        self.body.head.len() + self.body.lines.len()
    }

    /// What stands under the text of `text` rows, in `room` rows for both: the question with its buttons, or what
    /// the picked answer does.
    fn under(&self, app: &App, th: &Theme, w: usize, text: usize, room: usize) -> (Vec<Line<'static>>, Vec<(Rect, usize)>) {
        // More and the kinds say it beside each row
        if let View::Question { .. } | View::ExplainAsk { .. } = app.view {
            let mut on = app.rows().and_then(|(sel, all)| all.into_iter().nth(sel));
            if let (Some(line), Some(b)) = (app.last.line(), &mut on) {
                b.line = line.into();
            }
            return (on.map(|b| buttons::under(th, &b, w, text, room)).unwrap_or_default(), vec![]);
        }
        // the question stays right over its buttons, however long the text is, and leaves the text a row
        let mut asks = self.asks.clone();
        let most = room.saturating_sub(3).max(1);
        if asks.len() > most {
            asks.truncate(most);
            let cut = format!("{}{}", asks[most - 1], th.g.ellipsis);
            let bold = Style::new().add_modifier(Modifier::BOLD);
            asks[most - 1] = Line::styled(th.g.trunc(&cut, w), bold);
        }
        if !asks.is_empty() && asks.len() < most {
            asks.insert(0, plain(""));
        }
        let n = asks.len();
        let (rows, mut at) = buttons::place(
            th,
            &self.buttons,
            if app.last.lit.is_some() { usize::MAX } else { app.lit },
            &self.row,
            text,
            room.saturating_sub(n),
        );
        asks.extend(rows);
        at.iter_mut().for_each(|(r, _)| r.y += n as u16);
        (asks, at)
    }

    /// Whether each button is a box in `room` rows, beside the text and the question over them.
    fn boxes(&self, room: usize) -> bool {
        let asks = self.asks.len() + usize::from(!self.asks.is_empty());
        let keep = self.text().min(buttons::TEXT) + asks;
        self.row.rows().is_some_and(|n| keep + n <= room)
    }

    /// The rows of `room` that are left for the pane's last lines, and the rows of the text that stay over them.
    /// The box and the buttons with their line come first.
    fn leaves(&self, app: &App, th: &Theme, w: usize, room: usize) -> (usize, usize) {
        let text = self.text();
        let least = self.row.least();
        let (keep, under) = match (&app.view, app.last.size()) {
            (View::Question { .. }, _) => (text, self.under(app, th, w, text, room).0.len()),
            // closed, it takes no button its box, and open none that is for a finger
            (_, size) => {
                let keep = text.min(if size == Size::Large { 3 } else { buttons::TEXT });
                let whole = self.row.rows().filter(|n| room > keep + n);
                (keep, whole.filter(|_| size == Size::Closed || app.tablet).unwrap_or(least))
            }
        };
        (room.saturating_sub(keep + under).min(app.last_wants(w)), keep)
    }
}

/// The rows that hold all of the view on a panel `w` wide, the help card too while it is open.
fn needs(app: &App, th: &Theme, w: u16, tick: u64) -> usize {
    // more than any window has, so nothing gives way
    const ALL: usize = 1000;
    let cols = crate::chrome::areas(Rect::new(0, 0, w, 1), false).cols();
    let page = measure(app, th, cols, tick, app.tablet);
    let mut lines = page.body.lines.len();
    let typed: usize = page.body.typing.iter().filter(|t| !t.head).map(|t| t.rows.1 - t.rows.0).sum();
    // the first box shows a hint while it is empty
    let typed = typed.max(usize::from(app.view == View::Compose && !app.lists()));
    if typed > 0 {
        // room for a few rows of words, then for a few more, so a letter seldom moves the window
        let room = BOX_ROWS.0 + typed.saturating_sub(BOX_ROWS.0).div_ceil(BOX_ROWS.1) * BOX_ROWS.1;
        lines += room - typed;
    }
    let text = page.body.head.len() + lines + app.last_wants(cols);
    let mut under = page.under(app, th, cols, page.text(), ALL).0.len();
    if let Some(rows) = page.row.rows().filter(|_| !page.buttons.is_empty()) {
        // the question over the buttons has an empty row before it
        let asks = page.asks.len() + usize::from(!page.asks.is_empty());
        under = under.max(asks + rows);
    }
    let rows = text + under + page.chips.0.len();
    let help = app.help.map_or(0, |_| help_rows(app, th, cols).len());
    crate::chrome::rows_for(rows, !app.named).max(crate::chrome::rows_for(help, !app.named))
}

/// The pane's last lines with the screen for themselves, and the box that goes back.
fn alone(
    f: &mut Frame,
    area: Rect,
    app: &App,
    th: &Theme,
    at: &crate::chrome::Areas,
    title: Option<(&str, crate::chrome::Fact<'_>)>,
) -> (usize, usize, Vec<Hit>) {
    let (inner, w) = (at.body, at.cols());
    let shell = crate::chrome::Shell {
        title,
        hints: vec![],
        count: String::new(),
    };
    shell.draw_at(f, area, at, th);
    let mut back = vec![Line::default(); 3];
    // under it an empty row would do nothing, over it one keeps a finger from the lines
    let lines = Rect {
        height: inner.height.saturating_sub(4),
        ..inner
    };
    let low = Rect {
        y: inner.bottom() - 3,
        width: w.min(BACK) as u16,
        height: 3,
        ..inner
    };
    buttons::cell(th, &mut back, app.last_back(), low.width.into(), true);
    f.render_widget(Paragraph::new(app.last.alone(th, pane(app), w, lines.height.into())), lines);
    f.render_widget(Paragraph::new(back), low);
    app.last.at.set(lines);
    app.listed.replace(0..0);
    app.text_at.set(Rect::ZERO);
    app.boxes_at.replace(vec![]);
    if let Some(top) = app.help {
        let (t, r) = overlay(f, area, app, th, top);
        app.text_at.set(crate::chrome::help_text(area));
        let tap = Tap::Key(KeyEvent::from(KeyCode::Esc));
        return (t, r, vec![Hit { at: area, tap }]);
    }
    let row = Rect { height: 1, ..lines };
    (0, 0, [row, low].map(|at| Hit { at, tap: Tap::Last(0) }).into())
}

/// The columns of the box that goes back from the pane's last lines.
const BACK: usize = 38;

/// The rows for words that the box opens with, and how many it gets when they are full.
const BOX_ROWS: (usize, usize) = (5, 4);

/// `tick` is tenths of a second since the call went out, so a render never reads
/// the clock. Returns the line count and rows, for [`App::fit`] (the overlay's
/// while open), and the frame's hit map.
pub fn render(f: &mut Frame, area: Rect, app: &App, th: &Theme, tick: u64) -> (usize, usize, Vec<Hit>) {
    let esc = Tap::Key(KeyEvent::from(KeyCode::Esc));
    // no hits under the floor: a tap on the card must not cancel a call that nobody can see
    if too_small(area) {
        crate::chrome::small_card(f, area, th, esc_does(app));
        app.text_at.set(Rect::ZERO);
        app.boxes_at.replace(vec![]);
        app.last.at.set(Rect::ZERO);
        return (0, 0, vec![]);
    }
    let (name, fact) = title(app, th);
    let heading = (!app.named).then_some((name.as_str(), crate::chrome::Fact::Name(&fact)));
    // the empty rows are there where all of the view fits beside them, the one over the key line first
    let spare = usize::from(area.height).saturating_sub(needs(app, th, area.width, tick));
    let frame = crate::chrome::areas_with(area, heading.is_some(), (spare > 1, spare > 0));
    let at = &frame;
    let (inner, w, all) = (at.body, at.cols(), at.rows());
    let mut page = measure(app, th, w, tick, app.tablet);
    let mut pads = page.chips.0.len();
    // tall tiles only while every row of the view fits: never a scroll they caused
    let text = page.text();
    let line = match app.view {
        View::Question { .. } | View::ExplainAsk { .. } => page.under(app, th, w, text, all.saturating_sub(pads)).0.len(),
        _ => 0,
    };
    let tall = app.tablet && text + line + pads <= all;
    if app.tablet && !tall {
        page = measure(app, th, w, tick, false);
        pads = page.chips.0.len();
    }
    let mut room = all.saturating_sub(pads);
    // reads them at this width
    app.last_wants(w);
    let fits = match app.view {
        View::Question { .. } => tall && text + line + app.last.opened() <= room,
        _ => page.boxes(room.saturating_sub(app.last.opened())),
    };
    app.last.beside(fits || !app.tablet);
    if app.last.size() == Size::Alone {
        return alone(f, area, app, th, &frame, heading);
    }
    let (left, keep) = page.leaves(app, th, w, room);
    if app.tablet && left == 0 && app.last_wants(w) > 0 {
        // no room for the row: a word at the bottom opens them, but takes no button its box
        page.body.footer.push(("^O".into(), "last lines".into()));
        let more = chips(th, &page.body, w);
        let taken = more.0.len() - page.chips.0.len();
        let boxes = if tall {
            text + line + taken <= room
        } else {
            !page.boxes(room) || page.boxes(room - taken)
        };
        if taken == 0 || boxes && room - taken >= page.row.least() + 3 {
            page.chips = more;
            room -= taken;
            pads += taken;
        }
    }
    let (last_rows, last_at) = app.last.draw(th, pane(app), w, left);
    let last_n = last_rows.len();
    if last_n == 0 && (app.last.lit.is_some() || app.last_wants(w) > 0) {
        app.last.gone();
    }
    let text = if last_n > 0 { keep } else { page.text() };
    let (mut acts, act_at) = page.under(app, th, w, text, room - last_n);
    let Page {
        body: mut b, chips: btn, ..
    } = page;
    let rows = all.saturating_sub(pads + last_n + acts.len());
    // short of a body row: the head's spacer goes, then the head scrolls with the body
    if b.head.len() >= rows && b.head.last().is_some_and(|l| l.width() == 0) {
        b.head.pop();
    }
    if b.head.len() >= rows {
        // the note stays put: a cap note scrolled off behind the cursor is never read
        let keep = b.pin.min(rows.saturating_sub(1));
        let rest = b.head.split_off(b.pin.min(b.head.len()));
        if keep < b.head.len() {
            b.head.truncate(keep);
            if let Some(l) = b.head.last_mut() {
                let t: String = l.spans.iter().map(|s| s.content.as_ref()).collect();
                *l = Line::styled(th.g.trunc(&format!("{t} {}", th.g.ellipsis), w), l.spans[0].style);
            }
        }
        let n = rest.len();
        b.lines.splice(0..0, rest);
        b.sel = b.sel.map(|(s, e)| (s + n, e + n));
        b.list.iter_mut().for_each(|s| *s += n);
        b.cursor = b.cursor.map(|c| c + n);
        for t in &mut b.typing {
            let (s, e) = t.rows;
            if !t.head {
                t.rows = (s + n, e + n);
            } else if s >= b.pin {
                (t.head, t.rows) = (false, (s - b.pin, e - b.pin));
            }
        }
        for ((s, e), _) in &mut b.taps {
            (*s, *e) = (*s + n, *e + n);
        }
        b.cells.iter_mut().for_each(|c| c.row += n);
    }
    let room = rows.saturating_sub(b.head.len());
    // the end of an answer is over the list that closes it
    if b.scroll == usize::MAX
        && let [s, .., e] = b.list[..]
        && e == b.lines.len()
    {
        b.scroll = s.saturating_sub(room);
    }
    let follows = (b.scroll, b.sel, b.cursor);
    if let Some(top) = app.window_at() {
        (b.scroll, b.sel, b.cursor) = (top, None, None);
    }
    for (rows, least) in std::mem::take(&mut b.gives) {
        let over = b.lines.len().saturating_sub(room);
        if over == 0 || rows.len() <= least {
            continue;
        }
        if least == 0 {
            b.lines.drain(rows);
            continue;
        }
        let keep = least.max(rows.len().saturating_sub(over));
        cut_rows(&mut b.lines, rows, keep, th, w);
    }
    let total = b.lines.len();
    let first = |room: usize, (scroll, sel, cursor): (usize, Option<(usize, usize)>, Option<usize>)| {
        let mut top = scroll.min(total.saturating_sub(room));
        if let Some((s, e)) = sel {
            top = top.min(s).max(e.saturating_sub(room).min(s));
        }
        if let Some(c) = cursor {
            top = top.max((c + 1).saturating_sub(room));
        }
        top
    };
    let at = (b.scroll, b.sel, b.cursor);
    let mut top = first(room, at);
    let cut = b.more && room > 1 && top + room < total;
    if cut {
        // the line that counts the rest has a row of its own, never the cursor's
        top = first(room - 1, at);
    }
    let mut last = top + if cut { room - 1 } else { room.min(total - top) };
    // the board's list says at its edges who is beyond them
    let edges = app.waits().filter(|_| total > room).map(|l| {
        let (shown, lines) = l.view(app.window_at().unwrap_or(app.top.get()), b.sel.map(|s| s.0), room, w, th);
        (top, last) = (shown.top, shown.last);
        lines
    });
    let edged = edges.is_some();
    let [over, under] = edges.unwrap_or_default();
    app.top.set(top);
    // a line was on screen when its last row was: each start but the first is the end of the line before it
    let ends = b.list.get(1..).unwrap_or_default();
    let from = ends.partition_point(|e| *e <= top);
    app.listed.replace(from..ends.partition_point(|e| *e <= last).max(from));
    // all of an entry, or its first rows at the top when it is longer than the window
    let whole = |s: usize, e: usize| s >= top && (e <= last || s == top);
    // where the window follows the picked row, there is no more of it to show
    let there = !edged && (last == top || first(last - top, follows) == top);
    // of a pick of words that is longer than the window, the end the keys are on
    let end = |s: usize, e: usize| e - s > last - top && follows.2.is_some_and(|c| (top..last).contains(&c));
    app.seen.set(there || follows.1.is_none_or(|(s, e)| whole(s, e) || end(s, e)));
    if !act_at.is_empty() && total <= room {
        b.footer.retain(|(_, v)| v != "scroll");
    }
    let cut_off = b.count && room > 0 && (top > 0 || last < total);
    if last_n > 0 && !b.footer.is_empty() {
        // after Enter and the numbers, so a short line drops it before them
        let numbers = b.footer.get(1).is_some_and(|(k, _)| k.starts_with(|c: char| c.is_ascii_digit()));
        b.footer.insert(1 + usize::from(numbers), ("^O".into(), "last lines".into()));
    }
    let shell = crate::chrome::Shell {
        title: heading,
        hints: if app.tablet { vec![] } else { std::mem::take(&mut b.footer) },
        count: if cut_off {
            format!("{}-{last} of {total}", top + 1)
        } else {
            String::new()
        },
    };
    let hints = shell.draw_at(f, area, &frame, th);
    let lasts = Rect {
        height: last_n as u16,
        ..inner
    };
    app.last.at.set(lasts);
    f.render_widget(Paragraph::new(last_rows), lasts);
    let inner = Rect {
        y: inner.y + lasts.height,
        height: inner.height - lasts.height,
        ..inner
    };
    // a tap on such a line lights the next row beyond it
    let beyond = [
        (over.is_some(), b.head.len(), top.wrapping_sub(1)),
        (under.is_some(), b.head.len() + usize::from(over.is_some()) + last - top, last),
    ];
    b.head.extend(over);
    let head = b.head.len();
    app.text_at.set(Rect {
        height: (head + last - top) as u16,
        ..inner
    });
    let boxes = b.typing.iter().filter_map(|t| {
        // the head is all on the screen, and none of it scrolls
        let (from, to, up) = if t.head { (0, head, 0) } else { (top, last, head) };
        let (s, e) = (t.rows.0.max(from), t.rows.1.min(to));
        (s < e).then(|| BoxAt {
            i: t.i,
            on: Rect::new(inner.x + t.x as u16, inner.y + (up + s - from) as u16, t.w as u16, (e - s) as u16),
            first: t.first + s - t.rows.0,
            above: s > t.rows.0,
            below: e < t.rows.1,
        })
    });
    app.boxes_at.replace(boxes.collect());
    let mut lines = b.head;
    lines.extend(b.lines.into_iter().skip(top).take(last - top));
    if cut {
        lines.push(crate::chrome::more(th, total - last));
    }
    lines.extend(under);
    // at the lower edge, where they stay while the text grows
    if !acts.is_empty() {
        lines.resize(rows, plain(""));
    }
    let act_y = inner.y + lines.len() as u16;
    lines.append(&mut acts);
    let (pads, pad_hits) = btn;
    // the keys to tap take the empty row over the key line, so that it is over them
    let down = u16::from(!pads.is_empty() && spare > 0);
    let low = Rect {
        y: inner.y + inner.height.saturating_sub(pads.len() as u16) + down,
        height: (pads.len() as u16).min(inner.height),
        ..inner
    };
    f.render_widget(
        Paragraph::new(lines),
        Rect {
            height: inner.height - low.height,
            ..inner
        },
    );
    if let (Some(BoxAt { on: at, first, .. }), Some((text, cur, m))) = (app.box_at(), app.marked_text()) {
        let rows = laid(text, Some(cur), at.width.into()).0;
        for (y, stops) in (at.y..at.bottom()).zip(rows.iter().skip(first)) {
            for (i, (_, col)) in stops.iter().enumerate().filter(|(_, s)| m.contains(&s.0)) {
                let to = stops.get(i + 1).map_or(col + 1, |s| s.1.max(col + 1));
                let cell = Rect::new(at.x + *col as u16, y, (to - col) as u16, 1);
                marked(f.buffer_mut(), cell.intersection(at), th);
            }
        }
    }
    f.render_widget(Paragraph::new(pads), low);
    if let Some(top) = app.help {
        let (t, r) = overlay(f, area, app, th, top);
        app.text_at.set(crate::chrome::help_text(area));
        app.boxes_at.replace(vec![]);
        return (t, r, vec![Hit { at: area, tap: esc }]);
    }
    let key = |(at, k)| Hit { at, tap: Tap::Key(k) };
    let mut hits: Vec<Hit> = hints.keys().map(key).collect();
    for Cell {
        word,
        row,
        cols: (from, to),
    } in b.cells
    {
        if (top..last).contains(&row) {
            hits.push(Hit {
                at: Rect::new(inner.x + from as u16, inner.y + (head + row - top) as u16, (to - from) as u16, 1),
                tap: Tap::Select(word),
            });
        }
    }
    for (_, y, row) in beyond.into_iter().filter(|(on, ..)| *on) {
        hits.push(Hit {
            at: Rect::new(inner.x, inner.y + y as u16, inner.width, 1),
            tap: Tap::Show(row),
        });
    }
    for ((s, e), tap) in b.taps {
        let tap = match tap {
            Tap::Pick(i) | Tap::Select(i) if !whole(s, e) => Tap::Show(i),
            tap => tap,
        };
        let (s, e) = (s.max(top), e.min(last));
        if s < e {
            let y = inner.y + (head + s - top) as u16;
            hits.push(Hit {
                at: Rect::new(inner.x, y, inner.width, (e - s) as u16),
                tap,
            });
        }
    }
    hits.extend(act_at.into_iter().map(|(r, i)| {
        Hit {
            at: Rect {
                x: inner.x + r.x,
                y: act_y + r.y,
                ..r
            }
            .intersection(inner),
            tap: Tap::Button(i),
        }
    }));
    hits.extend(last_at.into_iter().enumerate().map(|(i, (x, wide))| Hit {
        at: Rect::new(lasts.x + x, lasts.y, wide, 1).intersection(lasts),
        tap: Tap::Last(i),
    }));
    let place = |hs: Vec<Hit>, r: Rect| {
        hs.into_iter().map(move |h| Hit {
            at: Rect {
                x: r.x + h.at.x,
                y: r.y + h.at.y,
                ..h.at
            }
            .intersection(r),
            ..h
        })
    };
    hits.extend(place(pad_hits, low));
    hits.retain(|h| !h.at.is_empty());
    // a line at the edge takes the place of a row
    (total + usize::from(edged), room, hits)
}

/// The tap a frame's hit map puts under a cell.
pub fn hit(hits: &[Hit], x: u16, y: u16) -> Option<Tap> {
    let p = ratatui::layout::Position { x, y };
    hits.iter().find(|h| h.at.contains(p)).map(|h| h.tap)
}

/// Draws the cells of `at` as marked text, all of it in the colour of the text: the others are made for the
/// window's background, and can't be read on that of the mark.
pub(crate) fn marked(buf: &mut Buffer, at: Rect, th: &Theme) {
    buf.set_style(
        at,
        match th.sel {
            Color::Reset => Style::new().add_modifier(Modifier::REVERSED),
            sel => Style::new().fg(th.value).bg(sel),
        },
    );
}

/// Marks the rows of a drag on the frame just drawn, and returns their text.
fn mark(buf: &mut Buffer, area: Rect, rows: std::ops::RangeInclusive<u16>, th: &Theme) -> String {
    let mut text = vec![];
    for y in rows {
        let (mut x, mut line) = (area.x, String::new());
        while x < area.right() {
            let c = &buf[(x, y)];
            let s = c.symbol();
            // the box's cursor is no part of its words. The ascii one is a pipe too, so it goes by its style
            let cursor = s == th.g.cursor && (!s.is_ascii() || c.modifier.contains(Modifier::REVERSED));
            line.push_str(if cursor { "" } else { s });
            // a wide letter's second cell is empty
            x += s.width().max(1) as u16;
        }
        text.push(line.trim_end().to_string());
        marked(buf, Rect::new(area.x, y, area.width, 1), th);
    }
    text.join("\n").trim_matches('\n').to_string()
}

/// A mouse event: a bare left press taps, on the text at its release, or starts a drag there, whose end
/// copies the rows it marked. The wheel scrolls. So one tap is one action; `now` feeds the tap guard.
/// Shift, Ctrl or Alt held is no tap: a click meant for the terminal.
pub fn mouse(app: &mut App, hits: &[Hit], m: MouseEvent, now: u64) {
    match m.kind {
        MouseEventKind::Down(MouseButton::Left) if m.modifiers.is_empty() => {
            let at = (m.column, m.row);
            if !app.box_pressed(at) {
                app.pressed(at, hit(hits, m.column, m.row), now);
            }
        }
        MouseEventKind::Drag(MouseButton::Left) => app.dragged((m.column, m.row)),
        MouseEventKind::Up(MouseButton::Left) => app.released(now),
        MouseEventKind::ScrollUp if !app.quit => app.wheel_at((m.column, m.row), true),
        MouseEventKind::ScrollDown if !app.quit => app.wheel_at((m.column, m.row), false),
        _ => {}
    }
}

static STOP: AtomicBool = AtomicBool::new(false);

/// Only a flag and a raise, both async-signal-safe: the loop does the cancel
/// and the restore, on its own thread.
extern "C" fn on_stop(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
    // crossterm turns SIGWINCH into an event, which wakes a blocked read.
    unsafe { libc::raise(libc::SIGWINCH) };
}

/// Two keys that came closer than this are not typed by a person. In a paste that comes with no marks, each
/// Enter comes with the keys beside it, 0 ms apart. A fast typist leaves 60 ms.
pub(super) const NEAR_MS: u64 = 10;
/// The last line end of such a paste may come alone, when the paste is split on its way. An Enter so
/// soon after letters that came [`NEAR_MS`] apart still belongs to them.
const SPLIT_MS: u64 = 200;

/// Whether a key came with others, closer than a person types ([`Pace`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Came {
    Alone,
    /// It is the first of them.
    First,
    /// It came after one of them.
    After,
}

/// When the last keys came, to tell a paste that comes with no marks from typing.
#[derive(Default)]
pub struct Pace {
    key: Option<u64>,
    /// The last letter that came with another key. None after an Enter: one held down comes alone.
    burst: Option<u64>,
}

impl Pace {
    /// How the key `k` came, at `now`. `more`: another one came right after it.
    pub fn came(&mut self, k: KeyCode, now: u64, more: bool) -> Came {
        let after = self.key.is_some_and(|at| now < at + NEAR_MS);
        let near = after || more;
        let late = k == KeyCode::Enter && self.burst.is_some_and(|at| now < at + SPLIT_MS);
        match k {
            KeyCode::Enter => self.burst = None,
            KeyCode::Char(_) if near => self.burst = Some(now),
            _ => {}
        }
        self.key = Some(now);
        match (after || late, more) {
            (true, _) => Came::After,
            (_, true) => Came::First,
            _ => Came::Alone,
        }
    }
}

/// Gives the panel the rows its next frame needs, before it is drawn, so no screen shows first at the wrong size.
fn sizes(app: &mut App, th: &Theme, tick: u64, ms: u64) -> bool {
    let (Some(own), Ok((w, _))) = (app.own.clone(), crossterm::terminal::size()) else {
        return false;
    };
    let rows = needs(app, th, w, tick);
    let Some(to) = app.grows(rows, w, ms).and_then(|rows| crate::push::panel_rows(&own, rows)) else {
        return false;
    };
    // tmux tells a pane's terminal at most once in 250 ms
    let until = std::time::Instant::now() + std::time::Duration::from_millis(400);
    while crossterm::terminal::size().is_ok_and(|now| now != to) && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    true
}

/// The panel's event loop. True: it left with an action, which cockpit-panel has.
pub fn run(app: &mut App) -> bool {
    if app.reopened {
        // before the first look, which already reads the tty into crossterm's queue
        crate::backend::flush_input();
    }
    // the pane's kept file, which this panel writes as it goes (#3428), on a thread of its own
    let kept_file = app.kept_file.clone();
    let mut saver = kept_file.clone().map(super::save::Saver::start);
    // a dead tty writes no action; the claude child goes with us by PDEATHSIG
    let opened = crate::backend::open_input(|| {
        let _ = crate::backend::mouse(false);
        // the last write is the hangup's: one under way ends first, and no later one starts
        super::save::stop();
        // #2900: the draft the loop holds in memory, in one bounded write
        if let Some(Err(e)) = super::action::keep_once() {
            crate::data::log(&format!("the draft could not be kept at the hangup, so it is lost: {e}"));
        }
    });
    if let Err(e) = opened {
        crate::out::err_line(format_args!("cockpit-tui: no usable terminal: {e}"));
        std::process::exit(1);
    }
    let th = Theme::load();
    // SAFETY: on_stop only stores an atomic and raises a signal.
    unsafe {
        libc::signal(libc::SIGHUP, on_stop as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_stop as *const () as libc::sighandler_t);
    }
    let mut term = match crate::backend::init(true, true) {
        Ok(t) => t,
        Err(e) => {
            crate::out::err_line(format_args!("cockpit-tui: {e}"));
            std::process::exit(1);
        }
    };
    let call = Call {
        timeout: app.limit,
        ..Call::from_env()
    };
    let born = std::time::Instant::now();
    let ms = move || born.elapsed().as_millis() as u64;
    // #2900: where a hangup keeps the draft
    let keep_to = std::env::var_os("COCKPIT_ACTION")
        .filter(|f| !f.is_empty())
        .map(std::path::PathBuf::from);
    super::action::keep_at(kept_file.clone());
    // work that came with no key, as a refused send's, is saved too
    if let Some(saver) = &mut saver {
        saver.touch(ms());
    }
    let mut ticked = false;
    let (mut sign, mut handed) = ("", false);
    let mut heading = Default::default();
    let mut pace = Pace::default();
    let (mut input, reader) = Input::start(ms);
    // a key that came before this was meant for the screen before
    let mut from = 0;
    loop {
        let stop = STOP.load(Ordering::SeqCst);
        if !stop && !app.quit {
            app.launch(&call);
            app.poll();
        }
        if let Some(words) = app.puts_by() {
            let put = crate::data::tmux_keep(&words, &app.pane);
            app.put_by(put.map_err(|e| e.refused_as(|why| why)));
        }
        if stop {
            break;
        }
        if sign != app.sign() {
            sign = app.sign();
            if let Some(w) = &app.watch {
                let _ = w.send(crate::push::Look::Sign(sign));
            }
        }
        if crate::push::pane_closed() {
            app.pane_closed();
        }
        if app.named && heading != title(app, &th) {
            heading = title(app, &th);
            if let Some(w) = &app.watch {
                let _ = w.send(crate::push::Look::Title(heading.0.clone(), heading.1.clone()));
            }
        }
        // held in memory as it is after each event, for a hangup and the exit, and written at a pause
        let keep = keep_to.clone().and_then(|path| super::action::Keep::of(app, path));
        // also in the turn in which a call ends: its answer came with no key
        let ticks = app.ticks();
        if let Some(saver) = &mut saver {
            if ticks || ticked {
                saver.touch(ms());
            }
            let of = |at| match &keep {
                Some(k) => k.file(at).map(Some).ok_or("it is more than a file keeps"),
                None => Ok(None),
            };
            // not while the panel closes: a note then would be used up unseen
            match (!app.quit).then(|| saver.save(of, ms(), super::action::clock())).flatten() {
                Some(Err(why)) => app.say_too(super::app::Level::Error, why),
                // saved again: what said otherwise goes, and a note that it was joined to stays
                Some(Ok(was)) => app.unsay(&was),
                None => {}
            }
        }
        ticked = ticks;
        if super::action::keep_set(keep) {
            app.unhid_held(kept_file.as_deref());
        }
        app.uncover();
        if app.leaves() {
            // the hand-over writes last: a save under way ends first
            super::save::stop();
            handed = app.action.is_some() && app.hands_over(keep_to.as_deref(), ms());
            // the person's words stay for this pane, as on any other close
            app.goes_there(keep_to.as_deref(), ms());
            if !app.quit {
                super::save::go();
                if let Some(saver) = &mut saver {
                    saver.again(ms());
                }
            }
            if app.quit {
                break;
            }
        }
        let tick = app.started.map_or(0, |t| (t.elapsed().as_millis() / 100) as u64);
        let (mut page, mut tiny) = ((0, 0, vec![]), false);
        let now = ms();
        if let Ok(size) = crossterm::terminal::size() {
            // the rows it asks for are those of the form it will have
            app.form(size);
        }
        let sized = sizes(app, &th, tick, now);
        if std::mem::take(&mut app.reopened) {
            // before the draw, as the screen can be read before that is done. One of this very ms came first
            from = ms() + 1;
        }
        let drawn = term.draw(|f| {
            app.form((f.area().width, f.area().height));
            tiny = too_small(f.area());
            page = render(f, f.area(), app, &th, tick);
            if let Some(rows) = app.marked() {
                app.mark(mark(f.buffer_mut(), app.text_at.get(), rows, &th));
            }
        });
        // before the disk is written, which may be slow: the screen can be read from here on
        let shown = ms();
        let unkept = app.keep_written();
        if drawn.is_err() {
            break;
        }
        app.shrunk(tiny);
        app.frame(shown);
        if sized {
            // a click aimed at the old place is dropped, but an Enter needs no aim
            app.wait.guard_taps(shown);
        }
        // the floor message and the pane's lines alone show no body: fitting to them would lose the scroll
        if !tiny && (app.last.size() != Size::Alone || app.help.is_some()) {
            app.fit(page.0, page.1);
        }
        if app.last.turned() || unkept {
            continue;
        }
        // Ticking only while a call is out or Explain's list is being collected
        // (#1000), so an idle panel costs no wakeups.
        let tick = app.ticks().then_some(100).or(app.reads_again()).map(|t| ms() + t);
        // the size that a click put off
        let later = app.press.again_until().filter(|t| *t > now);
        let tick = tick
            .into_iter()
            .chain(later)
            .chain(saver.as_ref().and_then(|s| s.due()).filter(|_| !app.quit))
            .min();
        let next = input.next(&mut app.wait, tick);
        if let (Some(saver), Ok(Some(_))) = (&mut saver, &next) {
            saver.touch(ms());
        }
        // a drag whose release got lost is over, so a later one of another drag copies nothing
        if matches!(&next, Ok(Some((_, e))) if !matches!(e, Event::Mouse(_))) {
            app.drag = None;
        }
        if let Ok(Some((at, e))) = &next {
            app.press = app.press.after(e, *at);
        }
        match next {
            Ok(Some((at, _))) if at < from => {}
            Ok(Some((at, Event::Key(k)))) => {
                let Ok(more) = (if app.presses(k) || app.opens(k) {
                    input.more(at)
                } else {
                    Ok(false)
                }) else {
                    break;
                };
                app.key_at(k, at, pace.came(k.code, at, more));
            }
            Ok(Some((_, Event::Paste(s)))) => app.paste(&s),
            Ok(Some((at, Event::Mouse(m)))) => mouse(app, &page.2, m, at),
            Ok(_) => {}
            Err(_) => break,
        }
        if let Some(t) = app.copy.take() {
            let how = crate::backend::copy(&t, &format!("{} chars", t.chars().count()));
            app.copied(&t, how);
        }
    }
    if !handed && (!app.quit || STOP.load(Ordering::SeqCst)) {
        app.stop();
    }
    // the exit writes last
    super::save::stop();
    input.end(reader);
    // the SIGHUP/SIGTERM path breaks out of the loop above and lands here too
    crate::backend::restore(crate::backend::Screen::Stdout, true);
    handed
}

/// One row of the list of refs: the ref from the pane's folder,
/// bare, drawn clean (a bidi mark or a control character in a name is not
/// drawn), a whole file marked.
fn basket_row(app: &App, r: &crate::refs::Ref, i: usize) -> String {
    let base = std::path::Path::new(&app.cap.path);
    let text = crate::pick::clean(&crate::basket::ref_line(r, base, false));
    let whole = if r.lines().is_none() { "  (whole file)" } else { "" };
    format!("[{}] {text}{whole}", i + 1)
}

/// Compose's help rows.
fn compose_help(app: &App, g: &Glyphs, ret: &str, bksp: &str, lr: &str) -> Vec<(String, String)> {
    let s = |k: &str, v: &str| (k.to_string(), v.to_string());
    vec![
        s(ret, "press the lit button: it writes the text"),
        s("/", "in an empty box: ask cockpit. A blank before it makes it text"),
        s("^J", "new line, as alt-Enter does"),
        s(g.key_tab, "the next button"),
        s(&format!("{bksp} ^W ^U"), "delete a char, a word, all of it"),
        s("a drag", "marks: a key deletes that or writes over it"),
        s("^Z", "bring back what ^U or a mark deleted"),
        s(lr, &format!("move; ^{} ^{} by a word", g.key_left, g.key_right)),
        s(g.key_updown, "the row above, below"),
        s("Home End", "line start, end; ^A ^E too"),
        s("Del", "delete the char after"),
        s("F1", "this help"),
        s(
            "esc",
            if app.compose_back.is_some() {
                "back to the answer"
            } else {
                "close the panel, your words are kept"
            },
        ),
        s("^C", "close the panel"),
    ]
}
