//! `cockpit-tui settings screen` (#3130): every setting in a list to search, with its value, its default
//! and where the value comes from. It only shows, so Enter does nothing.
use super::{Entry, Found};
use crate::buttons::{self, Button};
use crate::panel::view::many;
use crate::pick::{self, Look, Opts, Outcome, Pick, Row};
use crate::theme::Theme;
use crossterm::event::{self, Event, KeyEventKind, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

/// Narrower than this a row has the name and the value alone, and the lines below the list say the rest.
const WIDE: usize = 60;
/// The list keeps this many rows, whatever the lines below it need.
const LIST_MIN: usize = 3;
/// From this height on there is a blank line above the columns and one above the lines below the list.
const TALL: u16 = 30;
/// The lines below the list for most settings, so the list moves only for a long value.
const BELOW: usize = 6;

struct Screen {
    pick: Pick,
    all: Vec<Entry>,
    wrong: Vec<Found>,
    /// Places to tap in place of keys.
    tablet: bool,
}

/// A variable that is set is no change of a setting, and its source says that it is set.
fn changed(e: &Entry) -> bool {
    e.changed && !e.option.is_empty()
}

/// The title's row is over the list's area.
fn under_title(area: Rect) -> Rect {
    let title = area.height.min(1);
    Rect {
        y: area.y + title,
        height: area.height - title,
        ..area
    }
}

/// The rows between the list and the lines below it: "more below", and a blank one with room for it.
fn gaps(area: Rect) -> usize {
    1 + usize::from(area.height >= TALL)
}

/// `text` in `w` columns, cut or filled up.
fn cell(th: &Theme, text: &str, w: usize) -> String {
    let text = th.g.trunc(text, w);
    let gap = w.saturating_sub(text.width());
    text + &" ".repeat(gap)
}

/// The widths of the name, the value, the default and the source in a row of `w`. A narrow row has no last two.
fn columns(w: usize) -> [usize; 4] {
    let w = w.saturating_sub(3);
    if w + 3 < WIDE {
        let name = w * 3 / 5;
        return [name, w - name, 0, 0];
    }
    let from = 12;
    let name = (w * 2 / 5).min(32);
    let default = (w - from - name) * 2 / 5;
    [name, w - from - name - default, default, from]
}

impl Screen {
    fn new(all: Vec<Entry>, wrong: Vec<Found>, tablet: bool) -> Self {
        let mut rows = vec![];
        let mut group = "";
        for (i, e) in all.iter().enumerate() {
            if e.group.0 != group {
                group = e.group.0;
                rows.push(Row {
                    key: vec![],
                    text: group.into(),
                });
            }
            rows.push(Row {
                key: i.to_string().into_bytes(),
                text: format!("{} {} {group} {}", e.name, e.option, e.about),
            });
        }
        let opts = Opts {
            prompt: "Find".into(),
            header: String::new(),
            preview: None,
            copy: false,
        };
        let mut pick = Pick::new(rows, &opts, None);
        pick.mark = ":";
        Self { pick, all, wrong, tablet }
    }

    fn entry(&self, row: &Row) -> Option<&Entry> {
        self.all.get(std::str::from_utf8(&row.key).ok()?.parse::<usize>().ok()?)
    }

    fn wrong(&self, e: &Entry) -> Option<&Found> {
        self.wrong.iter().find(|f| !e.option.is_empty() && f.option == e.option)
    }

    /// What the chosen setting is, in lines of `w`.
    fn about(&self, th: &Theme, w: usize) -> Vec<Line<'static>> {
        let Some(e) = self.pick.shown.get(self.pick.sel).and_then(|&i| self.entry(&self.pick.rows[i])) else {
            return vec![];
        };
        let (value, meta) = (Style::new().fg(th.value), Style::new().fg(th.meta));
        let how = "Only shows now. Change: cockpit-tui settings set <option> <value>";
        let mut out = many(how, w, "", meta);
        out.extend(many(&format!("{}: {}", e.name, e.about), w, "", value));
        if let Some(f) = self.wrong(e) {
            out.extend(many(&format!("! It {}: {}.", f.wrong, f.right), w, "", Style::new().fg(th.needs)));
        }
        let was = if e.was.is_empty() { String::new() } else { format!(" ({})", e.was) };
        out.extend(many(&format!("Now: {}{was}", e.now), w, "", value));
        if !e.rule.is_empty() {
            out.extend(many(&e.rule, w, "", meta));
        }
        if !e.option.is_empty() {
            out.extend(many(&format!("Option: {}", e.option), w, "", meta));
        }
        out
    }

    /// Gives the lines below the list their room, and keeps the selection on the screen.
    fn fit(&mut self, th: &Theme, area: Rect) {
        let list = under_title(area);
        // off a heading, so that the lines measured are those of a setting
        self.pick.clamp(list);
        let need = self.about(th, usize::from(area.width).saturating_sub(2)).len().max(BELOW) + gaps(area);
        // the search, the columns and the footer have a row each
        let room = usize::from(list.height).saturating_sub(2 + gaps(area) + LIST_MIN);
        self.pick.below = need.min(room) as u16;
        let [name, now, default, from] = columns(usize::from(area.width).saturating_sub(2));
        let mut head = format!("  {}{}", cell(th, "Setting", name), cell(th, "Now", now));
        if from > 0 {
            head += &format!("{}From", cell(th, "Default", default));
        }
        self.pick.header = "\n".repeat(gaps(area) - 1) + &head;
        self.pick.clamp(list);
    }

    fn row(&self, th: &Theme, row: &Row, chosen: bool, w: usize) -> Line<'static> {
        let Some(e) = self.entry(row) else {
            let st = Style::new().fg(th.accent).add_modifier(Modifier::BOLD);
            return Line::styled(format!(" {}", th.g.trunc(&row.text, w)), st);
        };
        let wrong = self.wrong(e).is_some();
        let mark = match (wrong, changed(e), th.g.ascii) {
            (true, ..) => "!",
            (_, true, true) => "*",
            (_, true, false) => "●",
            _ => " ",
        };
        let colour = if wrong { th.needs } else { th.value };
        let mut st = Style::new().fg(colour);
        if chosen {
            st = st.add_modifier(Modifier::BOLD);
        }
        let [name, now, default, from] = columns(w);
        // a column's last cell stays empty, so two long texts don't run together
        let col = |text: &str, w: usize| cell(th, &th.g.trunc(text, w.saturating_sub(1)), w);
        Line::from(vec![
            Span::styled(if chosen { th.g.active } else { " " }, Style::new().fg(th.accent)),
            Span::styled(mark, Style::new().fg(if wrong { th.needs } else { th.accent })),
            Span::styled(format!(" {}{}", col(e.name, name), col(&e.now, now)), st),
            Span::styled(
                format!("{}{}", col(&e.default, default), cell(th, e.from, from)),
                Style::new().fg(if wrong { th.needs } else { th.meta }),
            ),
        ])
    }

    fn close(&self) -> [Button<()>; 1] {
        [Button {
            act: (),
            name: "Close",
            line: String::new(),
            paid: false,
        }]
    }

    fn render(&self, f: &mut Frame, th: &Theme) {
        let area = f.area();
        let list = under_title(area);
        let hints = [("esc", "close"), (th.g.key_updown, "choose"), ("type", "search"), ("F1", "keys")];
        let help = [
            ("any key", "adds to the search"),
            ("⌫  ^U", "delete a letter / clear the search"),
            (th.g.key_updown, "one row"),
            ("PgUp PgDn", "a page"),
            ("Home End", "first / last"),
            ("click, wheel", "choose a row / scroll"),
            ("esc", "close"),
        ];
        let owned = |ps: &[(&str, &str)]| ps.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let row = |r: &Row, chosen: bool, w: usize| self.row(th, r, chosen, w);
        let look = Look {
            title: Some("settings"),
            hints: Some(if self.tablet { vec![] } else { owned(&hints) }),
            help: Some(owned(&help)),
            row: Some(&row),
            ..Look::default()
        };
        // the card for a small window and the help take the whole area
        if pick::too_small(list) || self.pick.help.is_some() {
            pick::render_with(f, if pick::too_small(list) { area } else { list }, &self.pick, th, &look);
            return;
        }
        let mut title = format!("Settings: {} changed", self.all.iter().filter(|e| changed(e)).count());
        match self.all.iter().filter(|e| self.wrong(e).is_some()).count() {
            0 => {}
            1 => title += ", 1 problem",
            n => title += &format!(", {n} problems"),
        }
        let bold = Style::new().fg(th.accent).add_modifier(Modifier::BOLD);
        f.render_widget(Line::styled(format!(" {title}"), bold), Rect { height: 1, ..area });
        pick::render_with(f, list, &self.pick, th, &look);

        let g = pick::geo(list, &self.pick);
        let w = usize::from(g.below.width).saturating_sub(2);
        let more = self.pick.top + usize::from(g.list.height) < self.pick.shown.len();
        let mut lines = vec![Line::styled(if more { "more below" } else { "" }, Style::new().fg(th.meta)).right_aligned()];
        let about = self.about(th, w);
        let room = usize::from(g.below.height).saturating_sub(gaps(area));
        lines.resize(gaps(area), Line::default());
        if about.len() > room && room > 0 {
            let cut = about.len() - (room - 1);
            lines.extend(about.into_iter().take(room - 1));
            lines.push(crate::chrome::more(th, cut));
        } else {
            lines.extend(about);
        }
        let below = Rect {
            x: g.below.x + 1,
            width: g.below.width.saturating_sub(2),
            ..g.below
        };
        f.render_widget(Paragraph::new(lines), below);
        if self.tablet {
            let (row, _) = buttons::draw(th, &self.close(), 0, w, 1);
            f.render_widget(Paragraph::new(row), foot(g.footer));
        }
    }

    /// Whether the tap closes the screen.
    fn mouse(&mut self, th: &Theme, m: MouseEvent, area: Rect) -> bool {
        let list = under_title(area);
        if self.tablet && matches!(m.kind, MouseEventKind::Down(MouseButton::Left)) {
            // no key has to be there: the help and the small card close with a tap too
            if pick::too_small(list) {
                return true;
            }
            if self.pick.help.take().is_some() {
                return false;
            }
            let at = foot(pick::geo(list, &self.pick).footer);
            let (_, places) = buttons::draw(th, &self.close(), 0, usize::from(at.width), 1);
            if m.row == at.y && places.iter().any(|(r, _)| (at.x + r.x..at.x + r.x + r.width).contains(&m.column)) {
                return true;
            }
        }
        self.pick.mouse(m, list);
        false
    }
}

fn foot(r: Rect) -> Rect {
    Rect {
        x: r.x + 1,
        width: r.width.saturating_sub(2),
        ..r
    }
}

pub(super) fn main() -> i32 {
    let mode = std::env::var("COCKPIT_PANEL_MODE").ok();
    let read = || {
        let tablet = crate::panel::tablet_mode(mode.as_deref(), crate::panel::is_termux())?;
        Ok(Screen::new(super::entries()?, super::wrong(&crate::data::every_global()?), tablet))
    };
    let mut s = match read() {
        Ok(s) => s,
        Err::<_, String>(why) => {
            crate::out::err_line(format_args!("cockpit-tui: {why}"));
            return 1;
        }
    };
    let th = Theme::load();
    let mut term = match pick::open_screen("settings") {
        Ok(t) => t,
        Err(code) => return code,
    };
    let code = loop {
        let area = pick::screen(&term);
        s.fit(&th, area);
        if term.draw(|f| s.render(f, &th)).is_err() {
            break 1;
        }
        match event::read() {
            Ok(Event::Key(k)) if k.kind != KeyEventKind::Release => {
                if s.pick.key(k, under_title(area)) == Outcome::Cancel {
                    break 0;
                }
            }
            Ok(Event::Mouse(m)) if s.mouse(&th, m, area) => break 0,
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break 1,
        }
    };
    drop(term);
    crate::backend::restore(crate::backend::Screen::Tty, false);
    code
}
