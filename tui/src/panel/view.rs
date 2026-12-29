//! The panel's screens and its event loop. Every body is wrapped by hand: a
//! ratatui `Wrap` panics on double-width graphemes (#2679).
use super::again::About;
use super::app::{
    App, Cure, DRAFT_COUNT, Do, InputKind, KINDS, Level, MAX_DRAFT, QUICK, SentHidden, Tap, View, assumed, boundary, needs_y, written,
};
use super::envelope::{Flow, OutType};
use super::request::Call;
use super::reuse::{Edit, Kind, Plan, Reuse, spaced};
use super::template::Form;
use super::words::{Cell, Picks};
use crate::buttons::{self, Button};
use crate::highlight::{self, Role};
use crate::theme::{Glyphs, Theme};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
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

/// The cursor after Up or Down in a text box `w` columns wide: the same column
/// on the row above or below, as drawn. Rows are visual: the box word-wraps
/// with the cursor glyph in it (`typed`), so this lays the text out the same way
/// and reads each grapheme's column back off the rows [`wrap`] made. A column
/// inside a wide symbol takes the symbol, a short row takes its end, and the
/// first or last row keeps the cursor where it is.
pub fn vertical(text: &str, cur: usize, w: usize, up: bool) -> usize {
    // one unit per drawn grapheme: (text, the offset a cursor there takes)
    let c = boundary(text, cur);
    let mut units: Vec<(&str, Option<usize>)> = Vec::new();
    let mut glyph = 0;
    for (o, g) in text.grapheme_indices(true).chain([(text.len(), "")]) {
        if o == c {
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
    // each row's stops, (offset, column), and the cursor's row and column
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
    let (row, col) = here;
    let to = if up { row.checked_sub(1) } else { Some(row + 1) };
    let Some(stops) = to.and_then(|t| rows.get(t)) else { return c };
    stops.iter().rev().find(|s| s.1 <= col).or(stops.first()).map_or(c, |s| s.0)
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
    /// Footer hints, `(key, verb)`, the most wanted first.
    footer: Vec<(String, String)>,
    /// Shows "N-M of T" when the lines do not fit.
    count: bool,
    /// A cut-off body ends in "… N more lines".
    more: bool,
    /// How many of the first `lines` give way, from the last one up, where the rest needs the room.
    gives: usize,
    /// Line ranges a tap selects or picks, in tablet mode.
    taps: Vec<((usize, usize), Tap)>,
    /// The same for a part of one line, by its columns.
    cells: Vec<Cell>,
    /// Confirm's yes and no, drawn big above the tap buttons in tablet mode.
    big: Vec<(String, Tap)>,
}

/// A rect a tap lands on, recorded by [`render`] every frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub at: Rect,
    pub tap: Tap,
}

/// Under 28 columns the armed Answer's esc hint or the title's pane id is cut;
/// under 7 rows Explain's heading leaves no body row.
pub const MIN_W: u16 = 28;
pub const MIN_H: u16 = 7;

/// The tablet's buttons take rows of their own: under 12, Result and Confirm at
/// 28 columns keep under 2 body rows beside them.
pub const TABLET_MIN_W: u16 = 28;
pub const TABLET_MIN_H: u16 = 12;

pub fn too_small(area: Rect, tablet: bool) -> bool {
    let (w, h) = if tablet { (TABLET_MIN_W, TABLET_MIN_H) } else { (MIN_W, MIN_H) };
    area.width < w || area.height < h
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

/// The person's words over a wait or a failure, the end of a long text only counted: what the screen
/// says of the call stays on it.
fn own(app: &App, g: &Glyphs, text: &str, w: usize, st: Style) -> Vec<Line<'static>> {
    let mut lines = read(app, text, w, st);
    if lines.len() > 6 {
        let n = lines.len() - 5;
        lines.truncate(5);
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
/// theme's tier, its lines already fitted, and the rest goes through
/// [`coded`]. Only the Answer view calls this: a Result's text is typed into
/// the pane, so its fence stays as written.
fn answered(th: &Theme, text: &str, w: usize, st: Style) -> Vec<Line<'static>> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = vec![];
    for part in highlight::split(&lines) {
        if let Some(body) = highlight::flow_body(&part, &lines) {
            let drawn = super::flow::render(&body, w, &th.g);
            out.extend(drawn.into_iter().map(|l| styled(l, st)));
            continue;
        }
        let shown = match part {
            highlight::Part::Code(f) => f.open..f.close.map_or(lines.len(), |c| c + 1),
            highlight::Part::Prose(r) => r,
        };
        out.extend(coded(th, &lines[shown].join("\n"), w, st));
    }
    out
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
        Role::Plain => st,
        Role::Keyword => st.fg(th.accent),
        Role::Str => st.fg(th.done),
        Role::Comment | Role::Fence => st.fg(th.meta),
        Role::Number => st.fg(th.running),
    }
}

/// One source line's spans laid onto [`wrap`]'s rows of it. The spans are of
/// the text as written, so the lexer sees a tab where the user typed one (a
/// `<<-` end word); each span's tabs become 4 spaces here, as [`many`] does.
/// wrap only drops spaces (at a break, and indentation past half the width),
/// so each row's chars are found in order in the source, its spaces skipped.
fn painted(th: &Theme, spans: &[(Role, &str)], w: usize, indent: &str, st: Style) -> Vec<Line<'static>> {
    let spans: Vec<(Role, String)> = spans.iter().map(|(r, t)| (*r, t.replace('\t', "    "))).collect();
    let src: String = spans.iter().map(|s| s.1.as_str()).collect();
    let roles: Vec<Role> = spans.iter().flat_map(|(r, t)| std::iter::repeat_n(*r, t.len())).collect();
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
                    role_style(th, roles[p - c.len_utf8()], st)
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

fn pills(xs: &[(&str, &str)]) -> Vec<(String, String)> {
    xs.iter()
        .filter(|(k, _)| !k.is_empty())
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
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

/// The key a footer hint names, as a tap; its last word, so `↵ y` is `y`. A
/// range or the arrows name no single key, and become no button.
fn tap_of(g: &Glyphs, k: &str) -> Option<Tap> {
    let t = k.rsplit(' ').next()?;
    let code = match t {
        "esc" => KeyCode::Esc,
        "F1" => KeyCode::F(1),
        "space" => KeyCode::Char(' '),
        _ if t == g.key_tab => KeyCode::Tab,
        _ if t == g.key_bksp => KeyCode::Backspace,
        _ if t == g.key_enter => KeyCode::Enter,
        _ => {
            let mut cs = t.chars();
            match (cs.next(), cs.next(), cs.next()) {
                (Some('^'), Some(c), None) => {
                    let k = KeyEvent::new(KeyCode::Char(c.to_ascii_lowercase()), KeyModifiers::CONTROL);
                    return Some(Tap::Key(k));
                }
                (Some(c), None, None) if c.is_ascii_graphic() && !c.is_ascii_digit() => KeyCode::Char(c),
                _ => return None,
            }
        }
    };
    Some(Tap::Key(KeyEvent::from(code)))
}

fn rect(x: usize, y: usize, w: usize, h: usize) -> Rect {
    Rect::new(x as u16, y as u16, w as u16, h as u16)
}

/// The big pair, `w` wide, for the top rows: the buttons that open them sit at
/// the bottom, so a double tap never lands on yes. Hits are relative to its top left.
fn bigs(th: &Theme, b: &Body, w: usize, big_tall: bool) -> (Vec<Line<'static>>, Vec<Hit>) {
    let (mut lines, mut hits) = (vec![], vec![]);
    if !b.big.is_empty() {
        let n = b.big.len();
        let each = w.saturating_sub(n - 1) / n;
        let mut rows: Vec<Line<'static>> = vec![];
        for (i, (label, tap)) in b.big.iter().enumerate() {
            // the last one takes the columns the division left over
            let bw = if i + 1 == n { w.saturating_sub(i * (each + 1)) } else { each };
            let st = Style::new().fg(th.accent).add_modifier(Modifier::BOLD);
            let one = if big_tall {
                let width = bw.saturating_sub(4);
                let text = th.g.trunc(label, width);
                boxed(th, i == 0, vec![Line::styled(format!("{text:^width$}"), st)], bw)
            } else {
                let width = bw.saturating_sub(2);
                let text = th.g.trunc(label, width);
                vec![Line::styled(format!("[{text:^width$}]"), st)]
            };
            hits.push(Hit {
                at: rect(i * (each + 1), 0, bw, one.len()),
                tap: *tap,
            });
            for (r, l) in one.into_iter().enumerate() {
                match rows.get_mut(r) {
                    Some(row) => {
                        row.spans.push(Span::raw(" "));
                        row.spans.extend(l.spans);
                    }
                    None => rows.push(l),
                }
            }
        }
        lines.extend(rows);
    }
    (lines, hits)
}

/// A `[ verb ]` chip per footer hint that names a key, wrapped to `w`, for the
/// bottom rows. Hits are relative to the rows' top left.
fn chips(th: &Theme, b: &Body, w: usize) -> (Vec<Line<'static>>, Vec<Hit>) {
    let (mut lines, mut hits) = (vec![], vec![]);
    let mut row: Vec<Span<'static>> = vec![];
    let mut x = 0;
    for (k, v) in &b.footer {
        let Some(tap) = tap_of(&th.g, k) else { continue };
        let chip = format!("[ {} ]", th.g.trunc(v, w.saturating_sub(4)));
        let cw = chip.width();
        if x > 0 && x + 1 + cw > w {
            lines.push(Line::from(std::mem::take(&mut row)));
            x = 0;
        }
        if x > 0 {
            row.push(Span::raw(" "));
            x += 1;
        }
        hits.push(Hit {
            at: rect(x, lines.len(), cw, 1),
            tap,
        });
        row.push(Span::styled(chip, Style::new().fg(th.accent)));
        x += cw;
    }
    if !row.is_empty() {
        lines.push(Line::from(row));
    }
    (lines, hits)
}

/// The footer of a screen with buttons (#3117): Enter first, then `keys` to move the light, then `own`.
fn row_hints(keys: &str, own: &[(&str, &str)]) -> Vec<(String, String)> {
    let (first, last) = ([("Enter", "press"), (keys, "move")], [("?", "keys"), ("esc", "back")]);
    pills(&[&first, own, &last].concat())
}

/// A list to pick from: each name, with its note beside it while that fits whole, else under it.
/// `button`: the lit entry is filled as a lit button is.
fn choices(b: &mut Body, th: &Theme, all: &[(&str, String)], sel: usize, w: usize, tall: bool, button: bool) {
    let tw = if tall { w.saturating_sub(4) } else { w };
    let meta = Style::new().fg(th.meta);
    let wide = all.iter().map(|x| x.0.width()).max().unwrap_or(0).min(tw.saturating_sub(2));
    for (i, (name, note)) in all.iter().enumerate() {
        let on = i == sel;
        let (mark, st) = if on {
            (th.g.active, Style::new().fg(th.accent).add_modifier(Modifier::BOLD))
        } else {
            (" ", Style::new().fg(th.value))
        };
        let fill = on && button;
        let (mark, st) = if fill { (th.g.lit, th.lit()) } else { (mark, st) };
        let note_st = if fill { st.remove_modifier(Modifier::BOLD) } else { meta };
        let mut rows = vec![styled(th.g.trunc(&format!("{mark} {name:<wide$}"), tw), st)];
        if rows[0].width() + 3 + note.width() <= tw {
            rows[0].spans.push(Span::styled(format!("   {note}"), note_st));
        } else {
            rows.extend(many(note, tw, "    ", note_st));
        }
        if fill {
            for l in &mut rows {
                l.spans.push(Span::styled(" ".repeat(tw.saturating_sub(l.width())), note_st));
            }
        }
        let r = push_entry(b, th, tall, on, rows, w, Tap::Pick(i));
        if on {
            b.sel = Some(r);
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
fn body(app: &App, th: &Theme, w: usize, high: usize, tick: u64, tall: bool) -> Body {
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
        footer: vec![],
        count: false,
        more: false,
        gives: 0,
        taps: vec![],
        cells: vec![],
        big: vec![],
    };
    // a tall tile's text sits inside its box
    let tw = if tall { w.saturating_sub(4) } else { w };
    let asks = app.again();
    let asked = |a: &About| asks.is_some_and(|q| q.about == *a);
    let note = app.note.as_ref().map(|n| (&n.level, &n.text));
    // a question's words are drawn from the question, so they are there as long as it is
    if let Some((level, text)) = asks.map(|q| (&Level::Warn, &q.words)).or(note) {
        let (g, fg) = match level {
            Level::Info => (th.g.idle, th.sky),
            Level::Warn => (th.g.needs, th.needs),
            Level::Error => (th.g.error, th.error),
        };
        b.head.extend(many(&format!("{g} {text}"), w, "", Style::new().fg(fg)));
        b.pin = b.head.len();
    }
    let run = app.run.as_ref();
    let back = app.leave_to().to_string();
    let help = ("?", "keys");
    match &app.view {
        View::Compose => {
            let n = app.draft.chars().count();
            if n > DRAFT_COUNT {
                let fg = if n >= MAX_DRAFT { th.needs } else { th.meta };
                b.head.push(styled(format!("{n}/{MAX_DRAFT}"), Style::new().fg(fg)));
            }
            let at;
            // with another button lit the keys are not in the box
            let cursor = if app.lit == 0 { cursor_style(th) } else { meta };
            if app.draft.is_empty() {
                // drawn, never typed: the draft stays empty
                let hint = th.g.trunc(&format!("type what you want{}", g.ellipsis), w.saturating_sub(1));
                let dim = meta.add_modifier(Modifier::DIM);
                (b.lines, at) = (vec![Line::from(vec![Span::styled(g.cursor, cursor), Span::styled(hint, dim)])], 0);
            } else {
                (b.lines, at) = typed(g, &app.draft, app.cur, w, value, cursor);
            }
            b.sel = Some((at, at + 1));
            b.scroll = usize::MAX;
            let esc = match &app.compose_back {
                Some(_) => "back",
                None if !app.tablet && w >= 76 => "close, words are kept",
                None => "close",
            };
            b.footer = pills(&[
                ("Enter", "press"),
                ("^J", "new line"),
                (g.key_tab, "next"),
                ("F1", "keys"),
                ("esc", esc),
            ]);
        }
        View::Kinds { sel } => {
            let rows: Vec<_> = app.kinds().iter().map(|x| (x.name, x.note.to_string())).collect();
            choices(&mut b, th, &rows, *sel, w, tall, false);
            b.lines.push(plain(""));
            b.lines.extend(many(
                "This choice is for one text. The next one is the usual kind again.",
                w,
                "",
                meta,
            ));
            b.footer = pills(&[(g.key_enter, "pick"), (g.key_updown, "move"), help, ("esc", "box")]);
        }
        View::Busy => {
            let reuse = app.reuse.as_ref().filter(|_| app.asks_reuse());
            let (model, words) = match (reuse, run) {
                (Some(r), _) => (app.reuse_model(), r.text.as_str()),
                (_, r) => r.map_or_else(Default::default, |r| (r.model.clone(), r.words())),
            };
            b.lines = own(app, g, words, w, value);
            b.gives = b.lines.len();
            b.lines.push(plain(""));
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
            let mut line = format!("{spin} {model} is {does}, {} s.", tick / 10);
            if !app.timeout.is_zero() {
                line.push_str(&format!(" It stops by itself at {} s.", app.timeout.as_secs()));
            }
            b.lines.extend(many(&line, w, "", Style::new().fg(th.running)));
            b.more = true;
            b.footer = pills(&[help, ("esc", "cancel")]);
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
                0 => "You decide, and say what you assumed".into(),
                _ => format!("You decide {}, and say what you assumed", r.left()),
            };
            let fixed = ["Something else: type it", &guess];
            let all = r.options.iter().map(|o| (o.label.as_str(), o.recommended));
            let rows: Vec<crate::chrome::Row> = all
                .chain(fixed.map(|x| (x, false)))
                .map(|(label, best)| crate::chrome::Row {
                    label: label.to_string(),
                    note: String::new(),
                    mark: " ".to_string(),
                    badge: best.then(|| "(Claude suggests this)".to_string()),
                    meta: vec![],
                    bar: vec![],
                    bar_full: 0,
                })
                .collect();
            // a tall option's box takes w - tw columns, as for every other tile
            let (head, options) = crate::chrome::question(th, &r.question, (1, 1), &rows, *sel, w, w - tw);
            // in the body, not the head: a long question must not push the options off
            b.lines.extend(head);
            for (i, rows) in options.into_iter().enumerate() {
                let t = push_entry(&mut b, th, tall, i == *sel, rows, w, Tap::Pick(i));
                if i == *sel {
                    b.sel = Some(t);
                }
            }
            b.count = true;
            let esc = if app.asked_before() { "the question before" } else { &back };
            b.footer = pills(&[(&digits(rows.len()), "answer"), (g.key_updown, "move"), help, ("esc", esc)]);
        }
        View::Input { kind, text, cur, back } => {
            let title = match kind {
                InputKind::Other => format!("your answer: {}", run.map_or("", |r| r.question.as_str())),
                InputKind::Explain => "what do you want to know about this screen?".into(),
                // the first question of an ask names what it is about (#365)
                InputKind::FollowUp => match run.map(|r| (&r.flow, r.log.is_empty())) {
                    Some((Flow::Ask(a), true)) => format!("ask about {}", a.at),
                    _ => "your follow-up question".into(),
                },
                InputKind::Change => String::new(),
            };
            if !title.is_empty() {
                b.head.extend(many(&title, w, "", label));
            }
            b.head.push(plain(""));
            let at;
            (b.lines, at) = typed(g, text, *cur, w, value, cursor_style(th));
            (b.scroll, b.sel) = (usize::MAX, Some((at, at + 1)));
            b.footer = pills(&[("Enter", "press"), ("F1", "keys"), ("esc", "back, words are kept")]);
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
            b.head.push(plain(""));
            b.lines = coded(th, text, w, value);
            if app.fixed().is_some() {
                b.lines.push(plain(""));
                b.lines.extend(many("It gives this same text every time.", w, "", meta));
            }
            b.scroll = *scroll;
            b.count = true;
            b.footer = row_hints(g.key_sides, &[(g.key_updown, "scroll")]);
        }
        View::Steps { items, sel, done, .. } => {
            if app.on_claude() {
                let run = "Run it yourself in a terminal: this pane runs Claude, not a shell.";
                b.head.extend(many(run, w, "", value));
            }
            b.head.push(plain(""));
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
                    last.spans.push(Span::styled(mark, Style::new().fg(th.done)));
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
            b.footer = row_hints(g.key_sides, &[(ud, "pick a step")]);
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
            // the short words where the whole ones do not fit under their name
            let long = |x: &Button<Do>| many(&x.line, w.saturating_sub(4), "    ", meta).len() + 3 > high;
            let line = |x: &Button<Do>| {
                if long(x) && !x.short.is_empty() {
                    x.short.clone()
                } else {
                    x.line.clone()
                }
            };
            let rows: Vec<(String, String)> = all.iter().map(|x| (name(x), line(x))).collect();
            let rows: Vec<_> = rows.iter().map(|(n, l)| (n.as_str(), l.clone())).collect();
            choices(&mut b, th, &rows, *sel, w, tall, true);
            b.footer = row_hints(g.key_updown, &[]);
        }
        View::Basket { sel } => {
            let n = app.basket.len();
            let what = format!("the prompt basket {d} {n} ref{}", if n == 1 { "" } else { "s" });
            b.head.push(styled(th.g.trunc(&what, w), bold));
            b.head.push(plain(""));
            if app.basket.is_empty() {
                b.lines.push(styled(th.g.trunc("empty: the viewer's a adds a ref", w), meta));
            }
            for (i, r) in app.basket.iter().enumerate() {
                let rows = crate::chrome::tile(th, i == *sel, i + 1, "", &basket_row(app, r, i), "", tw);
                let t = push_entry(&mut b, th, tall, i == *sel, rows, w, Tap::Pick(i));
                if i == *sel {
                    b.sel = Some(t);
                }
            }
            b.footer = pills(&[("d", "remove"), ("D", "all"), help, ("esc", "back")]);
        }
        // the list itself is drawn by render, in the body's place
        View::History => {
            let Some(p) = &app.past else { return b };
            let scope = if p.all { "this project" } else { "see all" };
            b.footer = pills(&[
                (g.key_enter, "open"),
                (g.key_tab, "read"),
                ("^E", scope),
                ("^X", "delete"),
                ("F1", "keys"),
                ("esc", "back"),
            ]);
        }
        View::Templates => {
            b.footer = pills(&[
                (g.key_enter, "fill in"),
                ("^E", "edit"),
                (g.key_tab, "read"),
                ("^X", "delete"),
                ("F1", "keys"),
                ("esc", "back"),
            ]);
        }
        View::Entry { scroll } => {
            let shelf = app.shelf.as_ref();
            let Some((from, text)) = shelf.map_or_else(|| app.past.as_ref()?.reading(g), |s| s.reading()) else {
                return b;
            };
            let (open, list) = if shelf.is_some() {
                ("", "templates")
            } else {
                (g.key_enter, "history")
            };
            b.head.push(styled(th.g.trunc(&from, w), heading));
            b.head.push(plain(""));
            b.lines = read(app, &text, w, value);
            b.scroll = *scroll;
            b.count = true;
            b.footer = pills(&[(open, "open"), (g.key_updown, "scroll"), help, ("esc", list)]);
        }
        View::Reuse { sel, .. } => {
            let Some(plan) = app.reuse.as_ref().and_then(Reuse::plan) else {
                return b;
            };
            b.head.push(plain(""));
            changes(&mut b, app, th, plan, *sel, w);
            b.count = true;
            let (ud, back) = match plan.edits.get(*sel) {
                Some(e) if !e.on => (g.key_updown, "put back in"),
                Some(_) => (g.key_updown, "take back"),
                None => ("", ""),
            };
            let space = if back.is_empty() { "" } else { "space" };
            b.footer = row_hints(g.key_sides, &[(space, back), (ud, "pick a change")]);
        }
        View::Words { from, to, .. } => {
            let Some(plan) = app.reuse.as_ref().and_then(Reuse::plan) else {
                return b;
            };
            let p = Picks::new(plan, g.place);
            b.head.push(plain(""));
            b.head.extend(many("Which words change from use to use?", w, "", label));
            b.head.push(plain(""));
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
                "",
                &[
                    (&format!("{}{}", g.key_sides, g.key_updown), "a word"),
                    ("Shift+arrows", "more words"),
                ],
            );
        }
        View::Delete { back } => {
            let (View::Result { text, .. }, Some(f)) = (&**back, &app.fill) else {
                return b;
            };
            b.head.push(plain(""));
            b.lines = coded(th, text, w, value);
            b.lines.push(plain(""));
            let from = b.lines.len();
            b.lines
                .extend(many(&format!("Delete the template {}?", f.id().title()), w, "", heading));
            b.sel = Some((from, b.lines.len()));
            b.footer = row_hints(g.key_sides, &[]);
        }
        View::Taken { id, there, .. } => {
            let places = |n: usize| match n {
                0 => "no places".into(),
                1 => "1 place".into(),
                n => format!("{n} places"),
            };
            let old = Form::read(id, there).map_or("cannot be read".into(), |f| format!("has {}", places(f.rows().len())));
            let new = app.reuse.as_ref().and_then(Reuse::plan).map_or(0, |p| p.form().rows().len());
            b.head.push(plain(""));
            b.lines = many(
                &format!("The saved {} {old}. The new one has {}.", id.name, places(new)),
                w,
                "",
                value,
            );
            b.footer = row_hints(g.key_sides, &[]);
        }
        View::Change | View::Name => {
            let Some(all) = app.boxes() else { return b };
            b.head.push(plain(""));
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
                if here {
                    b.sel = Some(t);
                    let beside = w >= LABEL + VALUE;
                    b.cursor = Some(from + at + usize::from(!beside));
                }
            }
            let switch = if app.on_whom() { "space" } else { "" };
            b.footer = pills(&[
                ("Enter", "press"),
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
            b.head.push(plain(""));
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
                    at += asks.len();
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
            b.lines.push(styled("Your prompt", heading));
            b.lines.extend(many(&text, w, "  ", value));
            b.count = true;
            b.footer = pills(&[
                ("Enter", "press"),
                (g.key_tab, "next"),
                ("PgUp PgDn", "scroll"),
                ("F1", "keys"),
                ("esc", "templates"),
            ]);
        }
        View::ExplainAsk { sel } => {
            let what = match app.session {
                Some(s) => format!("Claude Code here {}", s.text()),
                None => format!("{} {d} {}", app.cap.name, app.cap.cmd),
            };
            b.head.push(styled(th.g.trunc("what do you want to know?", w), bold));
            b.head.extend(many(&what, w, "", meta));
            b.head.push(plain(""));
            let words = "In your own words";
            for (i, shown) in QUICK.iter().map(|q| q.0).chain([words]).enumerate() {
                let rows = crate::chrome::tile(th, i == *sel, i + 1, "", shown, "", tw);
                let t = push_entry(&mut b, th, tall, i == *sel, rows, w, Tap::Pick(i));
                if i == *sel {
                    b.sel = Some(t);
                }
            }
            let n = digits(QUICK.len() + 1);
            b.footer = pills(&[(&n, "pick"), (g.key_enter, "ask"), help, ("esc", "back")]);
        }
        View::Answer { scroll } => {
            let Some(r) = run else { return b };
            // drawn from the collector's own lines, never the model's (#1000)
            if let Some((head, lines)) = app.changes_shown() {
                b.lines.extend(many(&head, w, "", label));
                for l in &lines {
                    b.lines.extend(many(l, w, "  ", meta));
                }
                b.lines.push(plain(""));
            }
            for (you, t) in &r.log {
                if *you {
                    b.lines.extend(many(&format!("you: {t}"), w, "", label));
                } else {
                    b.lines.extend(answered(th, t, w, value));
                }
                b.lines.push(plain(""));
            }
            let mut hints = vec![];
            if let Some(p) = &r.ready {
                b.lines.push(styled("prompt for the agent:", heading));
                b.lines.extend(many(p, w, "  ", Style::new().fg(th.done)));
                hints.extend([("i", "insert"), ("s", "send")]);
            }
            hints.push(("f", "follow up"));
            // the answer can go to the agent as a draft (#365 child 5, #1571), after
            // the prompt's keys and the follow-up, so a narrow footer keeps those longest
            if app.answer_drafts() {
                hints.push(("c", "compose"));
            }
            hints.extend([(g.key_updown, "scroll"), help, ("esc", "back")]);
            b.footer = pills(&hints);
            let armed = asked(&About::Discard);
            if armed && app.tablet {
                // the esc chip becomes keep it in place, so a second tap on back keeps;
                // n is a key Answer leaves unbound, and discard is up top, away from it
                for p in b.footer.iter_mut().filter(|p| p.0 == "esc") {
                    *p = ("n".into(), "keep it".into());
                }
                let k = |c| Tap::Key(KeyEvent::from(c));
                b.big = vec![("discard it".into(), k(KeyCode::Esc)), ("keep it".into(), k(KeyCode::Char('n')))];
            } else if armed {
                b.footer = pills(&[("esc q", "again discards it"), ("any other key", "keeps it")]);
            }
            b.scroll = *scroll;
            b.count = true;
        }
        View::Confirm {
            text,
            send,
            warn: ws,
            scroll,
            ..
        } => {
            for x in ws {
                b.head.extend(many(&tiered(g, x), w, "", Style::new().fg(th.error)));
            }
            // the pane by its label, never its id (#1407)
            let who = app.cap.label.as_ref().map_or_else(|| "the pane".to_string(), |l| l.spelled(g.dot));
            let ask = if app.basket_confirm() {
                // the basket's send (#365, D2): both ways are offered, Enter's named
                format!(
                    "this goes to {who} ({}): {} or i inserts it, no Enter; s sends it with Enter",
                    app.cap.cmd, g.key_enter
                )
            } else if *send {
                format!("send this to {who} ({}) and press Enter?", app.cap.cmd)
            } else {
                format!("insert this into {who} ({}), no Enter?", app.cap.cmd)
            };
            b.head.extend(many(&ask, w, "", bold));
            b.head.push(plain(""));
            b.lines = many(text, w, "  ", value);
            b.scroll = *scroll;
            b.count = true;
            b.more = true;
            let key = |c| Tap::Key(KeyEvent::from(KeyCode::Char(c)));
            b.footer = if app.basket_confirm() && app.tablet {
                let (send, ins, no) = (key('s'), key('i'), key('n'));
                b.big = vec![("send".into(), send), ("insert".into(), ins), ("no".into(), no)];
                pills(&[help])
            } else if app.basket_confirm() {
                let ins = format!("i {}", g.key_enter);
                let ud = g.key_updown;
                pills(&[("s", "send"), (&ins, "insert"), (ud, "scroll"), help, ("esc n", "cancel")])
            } else if app.tablet {
                // yes is y, never Enter: a tap held over must not fire a multi-line send
                let yes = if *send { "yes, send" } else { "yes, insert" };
                let y = |c| Tap::Key(KeyEvent::from(KeyCode::Char(c)));
                b.big = vec![(yes.into(), y('y')), ("no".into(), y('n'))];
                pills(&[help])
            } else if needs_y(text, *send) {
                pills(&[
                    ("y", "confirm"),
                    (g.key_updown, "scroll"),
                    (g.key_enter, "is off: multi-line"),
                    help,
                    ("esc n", "cancel"),
                ])
            } else {
                pills(&[
                    (&format!("{} y", g.key_enter), "confirm"),
                    (g.key_updown, "scroll"),
                    help,
                    ("esc n", "cancel"),
                ])
            };
        }
        // #2875: the refusal over the draft, as the send's confirm is: its lines, then its keys
        View::Refused { lines, verb, .. } => {
            let armed = asked(&About::SendToShell);
            b.head.extend(many("not sent", w, "", bold));
            for l in lines {
                b.lines.extend(many(l, w, "", Style::new().fg(th.error)));
            }
            let (yes, tap) = match (*verb, armed) {
                ("paste", true) => ("again inserts it", "insert!"),
                ("paste", false) => ("insert anyway", "insert"),
                (_, true) => ("again sends it", "send!"),
                (_, false) => ("send anyway", "send"),
            };
            b.more = true;
            let key = |c| Tap::Key(KeyEvent::from(KeyCode::Char(c)));
            let esc = Tap::Key(KeyEvent::from(KeyCode::Esc));
            b.footer = if app.tablet {
                // armed, yes moves to the far end: a double tap on "send" lands on back. Short
                // words, so three buttons fit in 40 columns.
                b.big = if armed {
                    vec![("back".into(), esc), ("copy".into(), key('c')), (tap.into(), key('y'))]
                } else {
                    vec![(tap.into(), key('y')), ("copy".into(), key('c')), ("back".into(), esc)]
                };
                vec![]
            } else {
                pills(&[("y", yes), ("c", "copy"), help, ("esc", "back")])
            };
        }
        View::Error { line, hint, .. } => {
            b.lines = many(line, w, "", Style::new().fg(th.error));
            if let Some(h) = hint {
                b.lines.extend(many(h, w, "", value));
            }
            b.lines.push(plain(""));
            b.lines.extend(own(app, g, run.map_or("", |r| r.words()), w, meta));
            b.more = true;
            b.footer = row_hints(g.key_sides, &[]);
        }
    }
    if matches!(app.view, View::Answer { .. }) {
        b.footer.insert(2.min(b.footer.len()), ("x".into(), "copy".into()));
    }
    b
}

/// The left title and the "N-M of T" indicator in `w` columns: the title gives
/// way first, then the arrows; the count is never cut, only dropped whole.
fn titles(th: &Theme, title: &str, ind: Option<(String, String)>, w: usize) -> (String, Option<String>) {
    // " panel · s:1 ": cut shorter, the title no longer says which pane it acts on
    const TITLE_MIN: usize = 12;
    let fit = |room: usize| {
        if room < 3 {
            String::new()
        } else {
            format!(" {} ", th.g.trunc(title, room - 2))
        }
    };
    let Some((full, bare)) = ind.filter(|_| w >= 18) else {
        return (fit(w), None);
    };
    for i in [&full, &bare] {
        let room = w.saturating_sub(i.width() + 1);
        if room >= TITLE_MIN {
            return (fit(room), Some(i.clone()));
        }
    }
    if bare.width() <= w {
        return (fit(w.saturating_sub(bare.width() + 1)), Some(bare));
    }
    (fit(w), None)
}

/// What a write of this kind makes, after "write".
fn what(out: OutType) -> &'static str {
    KINDS.iter().find(|k| k.out == out).map_or("", |k| k.what)
}

/// The title of a view that says what it writes or wrote (#3108). The others name the pane alone.
fn heads(app: &App, th: &Theme) -> Option<String> {
    let rule = th.g.round.horizontal_top.repeat(2);
    let what = match &app.view {
        View::Compose => format!("Write {}", what(app.out)),
        View::Kinds { .. } => "Write something else".into(),
        View::Input {
            kind: InputKind::Change, ..
        } => "What should change?".into(),
        View::More { back, .. } if matches!(**back, View::Steps { .. }) => "More for this step".into(),
        View::More { back, .. } if **back == View::Compose => "More for what you write".into(),
        View::More { .. } => "More for this text".into(),
        View::Busy if app.asks_reuse() => return Some(format!("Make it reusable {rule} Claude is looking for what changes")),
        // the name in the title is the file's, also when another one is typed
        View::Busy => match app.run.as_ref().map(|r| &r.flow) {
            Some(Flow::Write { out, .. }) => format!("Writing {}", what(*out)),
            Some(Flow::Fix { .. }) => "Fixing your spelling".into(),
            Some(Flow::Ask(_)) => "Reading the code".into(),
            Some(f) if app.explores(f) => "Reading the folder".into(),
            _ => "Reading the screen".into(),
        },
        View::Question { .. } => {
            let r = app.run.as_ref()?;
            let at = r.rounds - r.ahead.len().min(r.rounds);
            return Some(format!("Claude asks {rule} {at} of at most {} questions", r.max));
        }
        View::Error { cure: Cure::Elsewhere, .. } => return Some("No call was made".into()),
        View::Error { .. } if app.run.as_ref().is_some_and(|r| r.flow.is_qa()) => return Some("No answer".into()),
        View::Error { .. } => return Some(format!("No answer {rule} your words are kept")),
        View::Reuse { .. } if app.edits().is_some() => return Some(format!("{} {rule} change the template", app.edits()?.name)),
        View::Change if app.edits().is_some() => return Some(format!("{} {rule} one place", app.edits()?.name)),
        View::Name if app.edits().is_some() => return Some(format!("{} {rule} save it", app.edits()?.name)),
        View::Words { .. } if app.edits().is_some() => return Some(format!("{} {rule} add a place", app.edits()?.name)),
        View::Taken { id, .. } if app.edits() == Some(id) => return Some(format!("{} {rule} changed meanwhile", id.name)),
        View::Reuse { .. } if app.reuse.as_ref().is_some_and(Reuse::changes) => {
            return Some(format!("Make it reusable {rule} check the changes"));
        }
        View::Reuse { .. } => return Some(format!("Make it reusable {rule} nothing to fill in")),
        View::Change => return Some(format!("Make it reusable {rule} one change")),
        View::Name => return Some(format!("Make it reusable {rule} name it")),
        View::Words { .. } => return Some(format!("Make it reusable {rule} add a place")),
        View::Taken { id, .. } => return Some(format!("Make it reusable {rule} {} is there already", id.name)),
        View::Fill => {
            let f = app.fill.as_ref()?;
            let n = f.rows().len();
            return Some(format!(
                "{} {rule} fill in {n} answer{}",
                f.id().name,
                if n == 1 { "" } else { "s" }
            ));
        }
        View::Delete { .. } => return Some(format!("{} {rule} delete it?", app.fill.as_ref()?.id().name)),
        View::Result { label, .. } if app.fixed().is_some() => return Some(format!("{label} {rule} a template with no places")),
        View::Result { label, .. } | View::Steps { label, .. } if app.picked() => {
            return Some(format!("{label} {rule} you picked this kind"));
        }
        View::Result { label, .. } | View::Steps { label, .. } => label.clone(),
        _ => return None,
    };
    let pane = app.cap.label.as_ref().map(|l| crate::data::role_title(&l.role, &l.title, th.g.dot));
    let runs = if app.on_claude() { "Claude" } else { &app.cap.cmd };
    Some(format!("{what} {rule} for {} ({runs})", pane.as_deref().unwrap_or("this pane")))
}

/// Drawn in place of every view under the floor: [`MIN_W`] x [`MIN_H`], or the tablet's.
fn small(f: &mut Frame, area: Rect, app: &App, th: &Theme) {
    let back = if app.esc_asks() { "only ^C closes here" } else { "esc goes back" };
    crate::chrome::floor(f, area, th, "panel", "make the window larger or rotate", back);
}

/// What esc on `v` goes back to, in the words the `?` overlay uses.
pub(super) fn named(v: Option<&View>) -> &'static str {
    match v {
        None | Some(View::Compose) => "the box",
        Some(View::Question { .. }) => "the question",
        Some(View::Result { .. }) => "the result",
        Some(View::Steps { .. }) => "the steps",
        Some(View::ExplainAsk { .. }) => "the questions",
        Some(View::History) => "the history",
        Some(View::Templates) => "the templates",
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
        s(&format!("Tab {}", g.key_right), "the next button"),
        s(&format!("Shift+Tab {}", g.key_left), "the button before"),
        s("Enter", "do what the lit button says, not in the first 0.75 seconds"),
    ];
    let ud = format!("{} j k", g.key_updown);
    let (ret, bksp) = (g.key_enter, g.key_bksp);
    let lr = format!("{} {}", g.key_left, g.key_right);
    let move_ = s(&ud, "move");
    let quit = s("q ^C", "close the panel");
    let help = s("? F1", "this help");
    let scroll = s("PgUp PgDn", "scroll a page");
    let all = match &app.view {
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
            s("q ^C", "cancel and close the panel"),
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
            s(&format!("{bksp} ^W ^U"), "delete a char, a word, all before"),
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
            help,
            s("esc", "back to the text, nothing is deleted"),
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
            scroll,
            help,
            s(
                "esc",
                if app.edits().is_some() {
                    "back to the templates, asks when you changed something"
                } else {
                    "back to the text, asks when there are changes"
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
                s(&format!("{bksp} ^W ^U"), "delete a char, a word, all before"),
                s(&lr, &format!("move; ^{} ^{} by a word", g.key_left, g.key_right)),
                scroll,
                s("F1", "this help"),
                s(
                    "esc",
                    if app.view == View::Fill {
                        "back to the templates, asks when you typed"
                    } else {
                        "back to the changes"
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
            s("d Del", "remove the selected ref from the pane's basket"),
            s("D", "empty the basket"),
            help,
            s("esc", "back to the box"),
            quit,
        ],
        View::History => vec![
            s("a letter", "filter by any text of an entry"),
            s(&format!("{bksp} ^U"), "delete a char, the whole filter"),
            s(&format!("{} ^N ^P", g.key_updown), "move"),
            s("PgUp PgDn", "move a page"),
            s(ret, "open it, to insert, send, copy or edit"),
            s(g.key_tab, "read it whole, with the request and answers"),
            s("^E", "see all projects, or this project alone"),
            s("^X", "delete it, on a second ^X"),
            s("F1", "this help"),
            s("esc", "back to the box"),
            s("^C", "close the panel"),
        ],
        View::Templates => vec![
            s("a letter", "filter by any text of a template"),
            s(&format!("{bksp} ^U"), "delete a char, the whole filter"),
            s(&format!("{} ^N ^P", g.key_updown), "move"),
            s("PgUp PgDn", "move a page"),
            s(ret, "fill it in for this pane"),
            s("^E", "edit it: its places, their questions, its name"),
            s(g.key_tab, "read it whole, with its questions"),
            s("^X", "delete it, on a second ^X"),
            s("F1", "this help"),
            s("esc", "back to the box"),
            s("^C", "close the panel"),
        ],
        View::Entry { .. } if app.shelf.is_some() => vec![
            s(&ud, "scroll"),
            scroll,
            help,
            s(&format!("esc {}", g.key_tab), "back to the templates"),
            quit,
        ],
        View::Entry { .. } => vec![
            s(ret, "open it, to insert, send, copy or edit"),
            s(&ud, "scroll"),
            scroll,
            help,
            s(&format!("esc {}", g.key_tab), "back to the history"),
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
        View::Answer { .. } => {
            let mut v = vec![
                s("i", "insert the prompt, no Enter"),
                s("s", "send the prompt with Enter"),
                s("f", "ask a follow-up"),
                s("x", "copy the prompt, else the answer"),
                s(&ud, "scroll"),
                scroll,
                help,
                s("esc q", "twice: drop it, back to the box"),
                s("^C", "close the panel"),
            ];
            // the answer can go to the agent as a draft (#365 child 5, #1571)
            if app.answer_drafts() {
                v.insert(0, s("c", "words for the agent, in the box: its prompt, or the Q and A"));
            }
            v
        }
        View::Confirm { back, .. } if app.basket_confirm() => vec![
            s("s", "send it, then Enter"),
            s(&format!("i y {ret}"), "insert it, no Enter"),
            s(&ud, "scroll"),
            scroll,
            help,
            s("esc n q", &format!("cancel, back to {}", named(Some(back)))),
            s("^C", "close the panel"),
        ],
        View::Confirm { back, .. } => vec![
            s("y", "confirm"),
            s(ret, "confirm, unless multi-line"),
            s(&ud, "scroll"),
            scroll,
            help,
            s("esc n q", &format!("cancel, back to {}", named(Some(back)))),
            s("^C", "close the panel"),
        ],
        View::Refused { back, .. } => vec![
            s("y", "send it anyway: the pane is read again first"),
            s("c", "copy it into a named tmux buffer"),
            s(&format!("esc {ret}"), &format!("back to {}", named(Some(back)))),
            help,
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

/// The `?` overlay over the whole panel. Returns the key count and rows, for
/// [`App::fit`] to clamp the scroll by.
fn overlay(f: &mut Frame, area: Rect, app: &App, th: &Theme, top: usize) -> (usize, usize) {
    crate::chrome::help(f, area, th, &keys(app, &th.g), top)
}

/// `tick` is tenths of a second since the call went out, so a render never reads
/// the clock. Returns the line count and rows, for [`App::fit`] (the overlay's
/// while open), and the frame's hit map, which only tablet mode has.
pub fn render(f: &mut Frame, area: Rect, app: &App, th: &Theme, tick: u64) -> (usize, usize, Vec<Hit>) {
    let esc = Tap::Key(KeyEvent::from(KeyCode::Esc));
    let anywhere = |on: bool| if on { vec![Hit { at: area, tap: esc }] } else { vec![] };
    // no hits under the floor: the card hides what esc would do (go back, cancel a call)
    if too_small(area, app.tablet) {
        small(f, area, app, th);
        return (0, 0, vec![]);
    }
    let d = th.g.dot;
    // no bars at the sides: tmux draws the pane's border, and a drag over lines would copy them (#3062)
    let w = area.width as usize;
    let all = (area.height as usize).saturating_sub(2);
    // the buttons go first: the big pair 3 rows tall only while the body keeps half the rows
    let pad = |b: &Body| {
        if !app.tablet {
            return ((vec![], vec![]), (vec![], vec![]));
        }
        let low = chips(th, b, w);
        (bigs(th, b, w, low.0.len() + 3 <= all / 2), low)
    };
    let mut b = body(app, th, w, all, tick, app.tablet);
    let (mut up, mut btn) = pad(&b);
    let row = |text: usize, up: usize, low: usize| {
        let room = all.saturating_sub(up + low);
        if let View::Question { sel, .. } = app.view {
            let on = app.answers().get(sel).map(|b| buttons::under(th, b, w, text, room));
            return (on.unwrap_or_default(), vec![]);
        }
        let btns = app.buttons(&app.view);
        buttons::draw(th, &btns, app.lit, w, text, room)
    };
    // tall tiles only while every row of the view fits: never a scroll they caused
    let text = b.head.len() + b.lines.len();
    let line = match app.view {
        View::Question { .. } => row(text, up.0.len(), btn.0.len()).0.len(),
        _ => 0,
    };
    if app.tablet && text + line + up.0.len() + btn.0.len() > all {
        b = body(app, th, w, all, tick, false);
        (up, btn) = pad(&b);
    }
    let (mut acts, act_at) = row(b.head.len() + b.lines.len(), up.0.len(), btn.0.len());
    let rows = all.saturating_sub(btn.0.len() + up.0.len() + acts.len());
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
        b.cursor = b.cursor.map(|c| c + n);
        for ((s, e), _) in &mut b.taps {
            (*s, *e) = (*s + n, *e + n);
        }
        b.cells.iter_mut().for_each(|c| c.row += n);
    }
    let follows = (b.scroll, b.sel, b.cursor);
    if let Some(top) = app.window_at() {
        (b.scroll, b.sel, b.cursor) = (top, None, None);
    }
    let mut room = rows.saturating_sub(b.head.len());
    let over = b.lines.len().saturating_sub(room);
    if b.gives > 0 && over >= b.gives {
        // the empty row under them goes too
        b.lines.drain(..=b.gives);
    } else if over > 0 && b.gives > 0 {
        let keep = b.gives - over;
        b.lines.drain(keep..b.gives);
        let last = &mut b.lines[keep - 1];
        let t: String = last.spans.iter().map(|s| s.content.as_ref()).collect();
        let st = last.spans.first().map_or(last.style, |s| s.style);
        *last = Line::styled(th.g.trunc(&format!("{t} {}", th.g.ellipsis), w), st);
    }
    let mut total = b.lines.len();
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
    app.top.set(top);
    let last = top + if cut { room - 1 } else { room.min(total - top) };
    // all of an entry, or its first rows at the top when it is longer than the window
    let whole = |s: usize, e: usize| s >= top && (e <= last || s == top);
    // where the window follows the picked row, there is no more of it to show
    let there = last == top || first(last - top, follows) == top;
    // of a pick of words that is longer than the window, the end the keys are on
    let end = |s: usize, e: usize| e - s > last - top && follows.2.is_some_and(|c| (top..last).contains(&c));
    app.seen.set(there || follows.1.is_none_or(|(s, e)| whole(s, e) || end(s, e)));
    // the board's "N-M of T" (board.rs header), arrows only where it can go
    let ind = (b.count && room > 0 && (top > 0 || last < total)).then(|| {
        let bare = format!(" {}-{last} of {total} ", top + 1);
        let mut full = bare.clone();
        if top > 0 {
            full.push_str(&format!("{}{top} ", th.g.up));
        }
        if last < total {
            full.push_str(&format!("{}{} ", th.g.down, total - last));
        }
        (full, bare)
    });
    // the pane by its label, never its id (#1407)
    let name = app
        .cap
        .label
        .as_ref()
        .map_or_else(|| "panel".to_string(), |l| format!("panel {d} {}", l.spelled(d)));
    let own = heads(app, th);
    let lead = if own.is_some() {
        th.g.round.horizontal_top.repeat(2)
    } else {
        String::new()
    };
    let name = own.unwrap_or(name);
    let name = if app.closed { format!("closed {d} {name}") } else { name };
    let (title, ind) = titles(th, &name, ind, w.saturating_sub(lead.width()));
    let mut block = Block::new()
        .borders(Borders::TOP | Borders::BOTTOM)
        .border_set(th.g.round)
        .border_style(Style::new().fg(th.label))
        .title(Line::from(vec![Span::raw(lead), Span::styled(title, Style::new().fg(th.accent))]));
    if !act_at.is_empty() && total <= room {
        b.footer.retain(|(_, v)| v != "scroll");
    }
    if !app.tablet {
        let foot = crate::chrome::footer(th, std::mem::take(&mut b.footer), w, 2);
        block = block.title_bottom(foot);
    }
    if let Some(n) = ind {
        block = block.title(Line::from(Span::styled(n, Style::new().fg(th.meta))).right_aligned());
    }
    let inner = block.inner(area);
    f.render_widget(block, area);
    let (tops, top_hits) = up;
    let high = Rect {
        height: (tops.len() as u16).min(inner.height),
        ..inner
    };
    f.render_widget(Paragraph::new(tops), high);
    let inner = Rect {
        y: inner.y + high.height,
        height: inner.height - high.height,
        ..inner
    };
    let head = b.head.len();
    let mut lines = b.head;
    lines.extend(b.lines.into_iter().skip(top).take(last - top));
    if cut {
        lines.push(crate::chrome::more(th, total - last));
    }
    // right under the text; for touch at the bottom, far from what a confirm draws at the top
    if app.tablet && !acts.is_empty() {
        lines.resize(rows, plain(""));
    }
    let act_y = inner.y + lines.len() as u16;
    lines.append(&mut acts);
    let (pads, pad_hits) = btn;
    let low = Rect {
        y: inner.y + inner.height.saturating_sub(pads.len() as u16),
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
    f.render_widget(Paragraph::new(pads), low);
    if let Some(top) = app.help {
        let (t, r) = overlay(f, area, app, th, top);
        return (t, r, anywhere(app.tablet));
    }
    let mut hits = vec![];
    let list = match (&app.view, &app.past, &app.shelf) {
        (View::History, Some(p), _) => Some(&p.pick),
        (View::Templates, _, Some(s)) => Some(&s.pick),
        _ => None,
    };
    if let Some(pick) = list {
        let at = Rect {
            y: inner.y + head as u16,
            height: inner.height.saturating_sub(low.height + head as u16),
            ..inner
        };
        match (&app.view, &app.past, &app.shelf) {
            (View::Templates, _, Some(s)) => s.draw(f, at, th),
            (_, Some(p), _) => p.draw(f, at, th),
            _ => {}
        }
        let rows = crate::pick::geo(at, pick).list;
        let drawn = pick.top..pick.top + rows.height as usize;
        app.seen.set(rows.height == 0 || pick.shown.is_empty() || drawn.contains(&pick.sel));
        // the first tap selects a row, one on the selected row opens it
        for (y, i) in (pick.top..pick.shown.len()).take(rows.height as usize).enumerate() {
            hits.push(Hit {
                at: Rect::new(rows.x, rows.y + y as u16, rows.width, 1),
                tap: if i == pick.sel { Tap::Pick(i) } else { Tap::Select(i) },
            });
        }
        (total, room) = (0, at.height as usize);
    }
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
    hits.extend(place(top_hits, high));
    hits.extend(place(pad_hits, low));
    hits.retain(|h| app.tablet && !h.at.is_empty());
    (total, room, hits)
}

/// The tap a frame's hit map puts under a cell.
pub fn hit(hits: &[Hit], x: u16, y: u16) -> Option<Tap> {
    let p = ratatui::layout::Position { x, y };
    hits.iter().find(|h| h.at.contains(p)).map(|h| h.tap)
}

/// A mouse event: a bare left press taps, and in tablet mode the wheel scrolls.
/// The release is ignored, so one tap is one action; `now` feeds the tap guard.
/// Shift, Ctrl or Alt held is no tap: a click meant for the terminal.
pub fn mouse(app: &mut App, hits: &[Hit], m: MouseEvent, now: u64) {
    match m.kind {
        MouseEventKind::Down(MouseButton::Left) if m.modifiers.is_empty() => {
            if let Some(t) = hit(hits, m.column, m.row) {
                app.tap(t, now);
            }
        }
        MouseEventKind::ScrollUp if app.tablet && !app.quit => app.wheel(true),
        MouseEventKind::ScrollDown if app.tablet && !app.quit => app.wheel(false),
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

fn transient(e: &std::io::Error) -> bool {
    matches!(e.kind(), std::io::ErrorKind::Interrupted | std::io::ErrorKind::WouldBlock)
}

/// Two keys closer than this are not typed by a person. In a paste that comes with no marks, each Enter
/// is read with the keys beside it, 0 ms apart. A fast typist leaves 60 ms.
const NEAR_MS: u64 = 10;
/// The last line end of such a paste may be read alone, when the paste is split on its way. An Enter so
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

/// When the last keys were read, to tell a paste that comes with no marks from typing.
#[derive(Default)]
pub struct Pace {
    key: u64,
    /// The last letter that came with another key. 0 after an Enter: one held down comes alone.
    burst: u64,
}

impl Pace {
    /// How the key `k`, read at `now`, came. `waited`: it was there before the last one was done. `more`:
    /// one waits right after it.
    pub fn came(&mut self, k: KeyCode, now: u64, waited: bool, more: bool) -> Came {
        let after = waited || now < self.key + NEAR_MS;
        let near = after || more;
        let late = k == KeyCode::Enter && now < self.burst + SPLIT_MS;
        match k {
            KeyCode::Enter => self.burst = 0,
            KeyCode::Char(_) if near => self.burst = now,
            _ => {}
        }
        self.key = now;
        match (after || late, more) {
            (true, _) => Came::After,
            (_, true) => Came::First,
            _ => Came::Alone,
        }
    }
}

/// The panel's event loop. True: it left with an action, which cockpit-panel has.
pub fn run(app: &mut App) -> bool {
    if app.reopened {
        // before the probe: its first poll already reads the tty into crossterm's queue
        crate::backend::flush_input();
    }
    // crossterm caches a failed event-reader init forever: probe before init.
    if let Err(e) = event::poll(Duration::ZERO) {
        crate::out::err_line(format_args!("cockpit-tui: no usable terminal: {e}"));
        std::process::exit(1);
    }
    // a dead tty writes no action; the claude child goes with us by PDEATHSIG
    crate::backend::exit_on_hangup(|| {
        let _ = crate::backend::mouse(false);
        // #2900: the draft the loop holds in memory, in one bounded write
        if let Some(Err(e)) = super::action::keep_once() {
            crate::data::log(&format!("the draft could not be kept at the hangup, so it is lost: {e}"));
        }
    });
    let th = Theme::load();
    // SAFETY: on_stop only stores an atomic and raises a signal.
    unsafe {
        libc::signal(libc::SIGHUP, on_stop as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_stop as *const () as libc::sighandler_t);
    }
    let mut term = match crate::backend::init(true, app.tablet) {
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
    let ms = || born.elapsed().as_millis() as u64;
    // #2900: where a hangup keeps the draft
    let keep_to = std::env::var_os("COCKPIT_ACTION")
        .filter(|f| !f.is_empty())
        .map(std::path::PathBuf::from);
    let (mut sign, mut handed) = ("", false);
    let (mut pace, mut keyed) = (Pace::default(), false);
    loop {
        if STOP.load(Ordering::SeqCst) {
            break;
        }
        if !app.quit {
            app.launch(&call);
            app.poll();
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
        // held in memory as it is after each event, written only by a hangup or the exit
        let work = super::action::work(app);
        super::action::keep_set(keep_to.clone().zip(work).map(|(path, w)| w.keep(path)));
        app.unhid_held();
        if app.leaves() {
            handed = app.action.is_some() && app.hands_over(keep_to.as_deref(), ms());
            if app.quit {
                break;
            }
        }
        let tick = app.started.map_or(0, |t| (t.elapsed().as_millis() / 100) as u64);
        let (mut page, mut tiny, mut size) = ((0, 0, vec![]), false, (0, 0));
        let drawn = term.draw(|f| {
            size = (f.area().width, f.area().height);
            tiny = too_small(f.area(), app.tablet);
            page = render(f, f.area(), app, &th, tick);
        });
        // before the disk is written, which may be slow: the screen can be read from here on
        let shown = ms();
        let unkept = app.keep_written();
        if drawn.is_err() {
            break;
        }
        app.shrunk(tiny);
        app.size = Some(size);
        app.frame(shown);
        // the floor message shows no body: fitting to it would lose the scroll
        if !tiny {
            app.fit(page.0, page.1);
        }
        if unkept {
            continue;
        }
        if std::mem::take(&mut app.reopened) {
            // a key typed before this first frame was shown is dropped, crossterm's queue too
            crate::backend::flush_input();
            while matches!(event::poll(Duration::ZERO), Ok(true)) {
                let _ = event::read();
            }
        }
        // Ticking only while a call is out or Explain's list is being collected
        // (#1000), so an idle panel costs no wakeups.
        let tick = app.ticks().then_some(100);
        let unread = crate::backend::wake_unread();
        // it came while the last key was handled and drawn, however long that took. A frame that no key
        // asked for, such as a tick's, says nothing of the one that came during it
        let waited = std::mem::take(&mut keyed) && matches!(event::poll(Duration::ZERO), Ok(true));
        let wait = app.wait.looks_for(ms()).into_iter().chain(tick).min();
        let ev = if let Some(wait) = wait {
            match event::poll(Duration::from_millis(wait)) {
                Ok(true) => event::read().map(Some),
                Ok(false) => {
                    app.wait.no_input(ms(), unread);
                    Ok(None)
                }
                Err(e) => Err(e),
            }
        } else {
            event::read().map(Some)
        };
        match ev {
            Ok(Some(Event::Key(k))) => {
                let now = ms();
                let more = app.presses(k) && matches!(event::poll(Duration::from_millis(NEAR_MS)), Ok(true));
                app.key_at(k, now, pace.came(k.code, now, waited, more));
                keyed = true;
            }
            Ok(Some(Event::Paste(s))) => app.paste(&s),
            Ok(Some(Event::Mouse(m))) if app.tablet => mouse(app, &page.2, m, ms()),
            Ok(_) => {}
            Err(e) if transient(&e) => {}
            Err(_) => break,
        }
        if let Some(t) = app.copy.take() {
            let how = crate::backend::copy(&t, &format!("{} chars", t.chars().count()));
            app.copied(&t, how);
        }
        // More's row flips the mode between two frames
        if let Err(e) = crate::backend::mouse(app.tablet) {
            app.say(Level::Warn, format!("could not switch the mouse: {e}"));
        }
    }
    if !handed && (!app.quit || STOP.load(Ordering::SeqCst)) {
        app.stop();
    }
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
        s("^J", "new line, as Alt+Enter does"),
        s(g.key_tab, "the next button, then the rows under them"),
        s(&format!("{bksp} ^W ^U"), "delete a char, a word, all before"),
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
