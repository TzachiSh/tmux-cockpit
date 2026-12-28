//! `cockpit-tui settings screen` (#3130): every setting in a tree of groups to search, with its value, its
//! default and where the value comes from. It only shows, so Enter only opens a group.
use super::{Entry, Found};
use crate::buttons::{self, Button};
use crate::panel::view::many;
use crate::pick::{self, Look, Opts, Outcome, Pick, Row};
use crate::theme::Theme;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

/// The list keeps this many rows, whatever the lines below it need.
const LIST_MIN: usize = 3;
/// From this height on there is a blank line above the list and one above the lines below the list.
const TALL: u16 = 30;
/// The lines below the list for most settings, so the list moves only for a long value.
const BELOW: usize = 5;
/// The most columns of a name, its indent with it.
const NAME: usize = 40;

struct Group {
    name: &'static str,
    about: &'static str,
    inside: &'static [Group],
}

const fn group(name: &'static str, about: &'static str) -> Group {
    Group { name, about, inside: &[] }
}

/// These two list settings that have a group of their own too, and are left out when they are empty.
const PROBLEMS: Group = group("Problems", "What the check says is wrong. A setting here is in its own group too.");
const CHANGED: Group = group(
    "Changed by you",
    "Every setting with another value than its default. Each is in its own group too.",
);
/// The groups as they are shown.
const TREE: [Group; 8] = [
    group(super::KEYS, "The keys after the prefix that open cockpit's screens."),
    group(super::LOOK, "Cockpit's status bar, its icons and its places to tap."),
    group(super::WINDOWS, "How large the popups are, and what opens a file."),
    group(super::PANEL, "How the panel looks, how hard its Claude thinks and what it keeps."),
    group(super::ACCOUNTS, "When cockpit switches to another account, and when it warns."),
    group(super::LAYOUTS, "How often cockpit saves your windows, and how many saves it keeps."),
    Group {
        name: "Advanced",
        about: "Settings that few people need: the hooks, the colours and the download.",
        inside: &[
            group(super::BACKGROUND, "What the hooks do, and what runs while no screen is open."),
            group(
                super::COLOURS,
                "The colours of the bar and the screens, for a dark and a light terminal.",
            ),
            group(super::DOWNLOAD, "Which cockpit-tui is fetched, and from where."),
        ],
    },
    Group {
        name: "Only to look at",
        about: "What changes cockpit too, but is no setting of it.",
        inside: &[
            group(
                super::ENVIRONMENT.0,
                "Environment variables that cockpit reads, as tmux passes them on.",
            ),
            group(
                super::FILES.0,
                "The files cockpit reads, and whether each is there. Never what is in them.",
            ),
            group(super::FIXED.0, "Limits that no setting moves."),
        ],
    },
];

/// One row of the list, with how deep it is in the tree.
#[derive(Clone, Copy)]
enum Node {
    Group(&'static Group, usize),
    /// An index into `all`.
    Setting(usize, usize),
    /// An index into `wrong`, for an option that is no setting.
    Stray(usize, usize),
    /// The group of what a search found under it: the group it is in, if any, and its own name.
    Found(&'static str, &'static str),
    Gap,
}

impl Node {
    fn depth(self) -> usize {
        match self {
            Node::Group(_, d) | Node::Setting(_, d) | Node::Stray(_, d) => d,
            Node::Found(..) | Node::Gap => 0,
        }
    }

    /// A row that is only read is never chosen.
    fn only_read(self) -> bool {
        matches!(self, Node::Found(..) | Node::Gap)
    }
}

struct Screen {
    /// The search line and the scrolling. Its rows are those of `nodes`.
    pick: Pick,
    nodes: Vec<Node>,
    /// The open group of each level.
    open: [Option<&'static str>; 2],
    /// The chosen row and the first one on the screen from before a search.
    kept: (usize, usize),
    /// A group was opened just now, so what is in it has to come on the screen.
    opened: bool,
    all: Vec<Entry>,
    wrong: Vec<Found>,
    /// Places to tap in place of keys.
    tablet: bool,
}

/// A variable that is set is no change of a setting, and its source says that it is set.
fn changed(e: &Entry) -> bool {
    e.changed && !e.option.is_empty()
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

impl Screen {
    fn new(all: Vec<Entry>, wrong: Vec<Found>, tablet: bool) -> Self {
        let opts = Opts {
            prompt: "Find".into(),
            header: String::new(),
            preview: None,
            copy: false,
        };
        let mut pick = Pick::new(vec![], &opts, None);
        pick.mark = ":";
        let mut s = Self {
            pick,
            nodes: vec![],
            open: [None; 2],
            kept: (0, 0),
            opened: false,
            all,
            wrong,
            tablet,
        };
        s.list();
        s
    }

    fn wrong(&self, e: &Entry) -> Option<&Found> {
        self.wrong.iter().find(|f| !e.option.is_empty() && f.option == e.option)
    }

    /// The rows right under a group.
    fn under(&self, g: &Group, depth: usize) -> Vec<Node> {
        let of = |is: &dyn Fn(&Entry) -> bool| {
            let found = self.all.iter().enumerate().filter(|(_, e)| is(e));
            found.map(|(i, _)| Node::Setting(i, depth)).collect()
        };
        if g.name == PROBLEMS.name {
            let row = |(i, f): (usize, &Found)| match self.all.iter().position(|e| e.option == f.option) {
                Some(at) => Node::Setting(at, depth),
                None => Node::Stray(i, depth),
            };
            self.wrong.iter().enumerate().map(row).collect()
        } else if g.name == CHANGED.name {
            of(&changed)
        } else {
            of(&|e| e.group.0 == g.name)
        }
    }

    /// Every setting in a group, those of the groups inside it too.
    fn holds(&self, g: &Group) -> Vec<Node> {
        let inside = g.inside.iter().flat_map(|g| self.holds(g));
        self.under(g, 0).into_iter().chain(inside).collect()
    }

    fn branch(&self, g: &'static Group, depth: usize, out: &mut Vec<Node>) {
        out.push(Node::Group(g, depth));
        if self.open[depth] == Some(g.name) {
            for inner in g.inside {
                self.branch(inner, depth + 1, out);
            }
            out.extend(self.under(g, depth + 1));
        }
    }

    fn tree(&self) -> Vec<Node> {
        let mut out = vec![];
        for g in [&PROBLEMS, &CHANGED] {
            if !self.under(g, 0).is_empty() {
                self.branch(g, 0, &mut out);
            }
        }
        if !out.is_empty() {
            out.push(Node::Gap);
        }
        for g in &TREE {
            self.branch(g, 0, &mut out);
        }
        out
    }

    /// What the search finds, each setting under its group.
    fn found(&self) -> Vec<Node> {
        let q = self.pick.query.to_lowercase();
        let mut out = vec![];
        let mut add = |of: &'static str, g: &'static Group| {
            let rows = self.under(g, 0).into_iter().filter(|n| {
                let Node::Setting(i, _) = *n else { return false };
                let e = &self.all[i];
                format!("{} {} {} {}", e.name, e.option, g.name, e.about)
                    .to_lowercase()
                    .contains(&q)
            });
            let rows: Vec<Node> = rows.collect();
            if !rows.is_empty() {
                out.push(Node::Found(of, g.name));
                out.extend(rows);
            }
        };
        for g in &TREE {
            add("", g);
            g.inside.iter().for_each(|inner| add(g.name, inner));
        }
        out
    }

    /// Makes the rows anew, after the search or an open group changed.
    fn list(&mut self) {
        self.nodes = if self.pick.query.is_empty() { self.tree() } else { self.found() };
        let row = |i: usize| Row {
            key: i.to_string().into_bytes(),
            text: String::new(),
        };
        self.pick.rows = (0..self.nodes.len()).map(row).collect();
        self.pick.shown = (0..self.nodes.len()).collect();
    }

    fn chosen(&self) -> Option<Node> {
        self.nodes.get(self.pick.sel).copied()
    }

    /// Opens a group or closes it. The light stays on it.
    fn turn(&mut self, g: &'static Group, depth: usize) {
        self.opened = self.open[depth] != Some(g.name);
        self.open[depth..].fill(None);
        if self.opened {
            self.open[depth] = Some(g.name);
        }
        self.list();
        let at = |n: &Node| matches!(n, Node::Group(o, _) if o.name == g.name);
        self.pick.sel = self.nodes.iter().position(at).unwrap_or(0);
    }

    /// From a row that is only read to the next one, on the way from `was`.
    fn step_off(&mut self, was: usize) {
        if self.chosen().is_some_and(Node::only_read) {
            let up = self.pick.sel > 0 && self.pick.sel < was;
            self.pick.sel = if up { self.pick.sel - 1 } else { self.pick.sel + 1 };
        }
    }

    /// Whether the key closes the screen.
    fn key(&mut self, k: KeyEvent, area: Rect) -> bool {
        let was = (self.pick.sel, self.pick.top);
        let searched = !self.pick.query.is_empty();
        if !searched && self.pick.help.is_none() && !pick::too_small(area) {
            match (k.code, self.chosen()) {
                (KeyCode::Enter, Some(Node::Group(g, d))) => {
                    self.turn(g, d);
                    return false;
                }
                (KeyCode::Right, Some(Node::Group(g, d))) => {
                    match self.open[d] == Some(g.name) {
                        true => self.pick.sel += 1,
                        false => self.turn(g, d),
                    }
                    return false;
                }
                (KeyCode::Left, Some(Node::Group(g, d))) if self.open[d] == Some(g.name) => {
                    self.turn(g, d);
                    return false;
                }
                (KeyCode::Left, Some(n)) => {
                    let parent = |p: &Node| matches!(p, Node::Group(_, d) if *d < n.depth());
                    self.pick.sel = self.nodes[..was.0].iter().rposition(parent).unwrap_or(was.0);
                    return false;
                }
                _ => {}
            }
        }
        let before = self.pick.query.clone();
        if self.pick.key(k, area) == Outcome::Cancel {
            return true;
        }
        if self.pick.query != before {
            if !searched {
                self.kept = was;
            }
            self.list();
            (self.pick.sel, self.pick.top) = if self.pick.query.is_empty() { self.kept } else { (0, 0) };
        }
        self.step_off(was.0);
        false
    }

    /// What the chosen row is, in lines of `w`.
    fn about(&self, th: &Theme, w: usize) -> Vec<Line<'static>> {
        let (value, meta, needs) = (Style::new().fg(th.value), Style::new().fg(th.meta), Style::new().fg(th.needs));
        let e = match self.chosen() {
            Some(Node::Group(g, _)) => return many(&format!("{}: {}", g.name, g.about), w, "", value),
            Some(Node::Stray(i, _)) => {
                let f = &self.wrong[i];
                return many(&format!("! {} {}: {}.", f.option, f.wrong, f.right), w, "", needs);
            }
            Some(Node::Setting(i, _)) => &self.all[i],
            Some(Node::Found(..) | Node::Gap) | None => return vec![],
        };
        let mut out = many(&format!("{}: {}", e.name, e.about), w, "", value);
        if let Some(f) = self.wrong(e) {
            out.extend(many(&format!("! It {}: {}.", f.wrong, f.right), w, "", needs));
        }
        let mut was = vec![e.was.as_str()];
        if !e.option.is_empty() && !e.changed {
            was.push("the default");
        }
        was.retain(|w| !w.is_empty());
        let was = if was.is_empty() {
            String::new()
        } else {
            format!(" ({})", was.join(", "))
        };
        out.extend(many(&format!("Now: {}{was}", e.now), w, "", value));
        if !e.rule.is_empty() {
            out.extend(many(&e.rule, w, "", meta));
        }
        if !e.option.is_empty() {
            out.extend(many(&format!("Option: {}", e.option), w, "", meta));
        }
        out
    }

    /// Gives the lines below the list their room, and keeps the chosen row on the screen.
    fn fit(&mut self, th: &Theme, area: Rect) {
        let need = self.about(th, usize::from(area.width).saturating_sub(2)).len().max(BELOW) + gaps(area);
        // the search and the footer have a row each
        let room = usize::from(area.height).saturating_sub(1 + gaps(area) + LIST_MIN);
        self.pick.below = need.min(room) as u16;
        self.pick.header = "\n".repeat(gaps(area) - 1);
        let settings = |of: &[Node]| of.iter().filter(|n| matches!(n, Node::Setting(..))).count();
        let all = self.all.len();
        self.pick.count = Some(match (self.pick.query.is_empty(), self.nodes.get(..=self.pick.sel)) {
            (true, _) => format!("{all} in all"),
            (false, Some(to)) => format!("{}/{} of {all}", settings(to), settings(&self.nodes)),
            (false, None) => format!("0 of {all}"),
        });
        self.pick.clamp(area);
        let (sel, rows) = (self.pick.sel, usize::from(pick::geo(area, &self.pick).list.height));
        if std::mem::take(&mut self.opened) {
            let depth = self.nodes[sel].depth();
            let inside = self.nodes[sel + 1..].iter().take_while(|n| n.depth() > depth).count();
            self.pick.top = self.pick.top.max((sel + 1 + inside).saturating_sub(rows).min(sel));
        }
        // the group of what was found shows with the first row under it
        if rows > 1 && self.pick.top == sel && sel > 0 && matches!(self.nodes[sel - 1], Node::Found(..)) {
            self.pick.top -= 1;
        }
    }

    /// The mark before a name: whether something is wrong there, and whether a value is changed.
    fn mark(&self, th: &Theme, wrong: bool, changed: bool) -> Span<'static> {
        let (text, colour) = match (wrong, changed) {
            (true, _) => ("!", th.needs),
            (_, true) => (if th.g.ascii { "*" } else { "●" }, th.accent),
            _ => (" ", th.value),
        };
        Span::styled(text, Style::new().fg(colour))
    }

    fn row(&self, th: &Theme, node: Node, chosen: bool, w: usize) -> Line<'static> {
        let light = Span::styled(if chosen { th.g.active } else { " " }, Style::new().fg(th.accent));
        let (mark, name, now, colour) = match node {
            Node::Gap => return Line::default(),
            Node::Found(of, name) => {
                let name = if of.is_empty() { name.into() } else { format!("{of}: {name}") };
                let st = Style::new().fg(th.accent).add_modifier(Modifier::BOLD);
                return Line::styled(format!(" {}", th.g.trunc(&name, w)), st);
            }
            Node::Group(g, depth) => {
                let holds = self.holds(g);
                let open = self.open[depth] == Some(g.name);
                let any = |is: &dyn Fn(&Entry) -> bool| holds.iter().any(|n| matches!(n, Node::Setting(i, _) if is(&self.all[*i])));
                let own = [PROBLEMS.name, CHANGED.name].contains(&g.name);
                let mark = match open || own {
                    true => self.mark(th, false, false),
                    false => self.mark(th, any(&|e| self.wrong(e).is_some()), any(&changed)),
                };
                let mut st = Style::new().fg(if g.name == PROBLEMS.name { th.needs } else { th.accent });
                if chosen {
                    st = st.add_modifier(Modifier::BOLD);
                }
                let count = format!(" {}", holds.len());
                let name = format!(" {} {}", crate::board::fold_mark(&th.g, !open), g.name);
                return Line::from(vec![
                    light,
                    Span::raw(" ".repeat(2 * depth)),
                    mark,
                    Span::styled(th.g.trunc(&name, w.saturating_sub(2 + 2 * depth + count.width())), st),
                    Span::styled(count, Style::new().fg(th.meta)),
                ]);
            }
            Node::Setting(i, _) => {
                let e = &self.all[i];
                let wrong = self.wrong(e).is_some();
                let colour = if wrong { th.needs } else { th.value };
                (self.mark(th, wrong, changed(e)), e.name.to_string(), e.now.clone(), colour)
            }
            Node::Stray(i, _) => (
                self.mark(th, true, false),
                self.wrong[i].option.clone(),
                "no setting".into(),
                th.needs,
            ),
        };
        let mut st = Style::new().fg(colour);
        if chosen {
            st = st.add_modifier(Modifier::BOLD);
        }
        let indent = 2 * node.depth();
        // the light, the mark and a blank cell after it
        let w = w.saturating_sub(3);
        let of_name = (w * 3 / 5).min(NAME);
        let room = of_name.saturating_sub(indent);
        // the last cell stays empty, so two long texts don't run together
        let name = cell(th, &th.g.trunc(&name, room.saturating_sub(1)), room);
        Line::from(vec![
            light,
            Span::raw(" ".repeat(indent)),
            mark,
            Span::styled(format!(" {name}"), st),
            Span::styled(th.g.trunc(&now, w - of_name), st),
        ])
    }

    fn close(&self) -> [Button<()>; 1] {
        [Button {
            act: (),
            name: "Close",
            line: String::new(),
            paid: false,
            opens: false,
        }]
    }

    fn render(&self, f: &mut Frame, th: &Theme) {
        let area = f.area();
        let mut hints = vec![("esc", "close"), (th.g.key_updown, "choose"), ("type", "search"), ("F1", "keys")];
        if let Some(Node::Group(g, d)) = self.chosen() {
            let open = self.open[d] == Some(g.name);
            hints.insert(2, (th.g.key_enter, if open { "shut" } else { "open" }));
        }
        let help = [
            ("any key", "adds to the search"),
            ("⌫  ^U", "delete a letter / clear the search"),
            (th.g.key_updown, "one row"),
            (th.g.key_enter, "open or close a group"),
            (th.g.key_right, "open a group / go into it"),
            (th.g.key_left, "close a group / go to the one around it"),
            ("PgUp PgDn", "a page"),
            ("Home End", "first / last"),
            ("click, wheel", "choose a row, open or close a group / scroll"),
            ("esc", "close"),
        ];
        let owned = |ps: &[(&str, &str)]| ps.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let node = |r: &Row| {
            std::str::from_utf8(&r.key)
                .ok()
                .and_then(|k| self.nodes.get(k.parse::<usize>().ok()?))
        };
        let row = |r: &Row, chosen: bool, w: usize| node(r).map_or_else(Line::default, |n| self.row(th, *n, chosen, w));
        let look = Look {
            title: Some("settings"),
            hints: Some(if self.tablet { vec![] } else { owned(&hints) }),
            help: Some(owned(&help)),
            row: Some(&row),
            ..Look::default()
        };
        // the card for a small window and the help take the whole area
        if pick::too_small(area) || self.pick.help.is_some() {
            pick::render_with(f, area, &self.pick, th, &look);
            return;
        }
        pick::render_with(f, area, &self.pick, th, &look);

        let g = pick::geo(area, &self.pick);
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
            let (row, _) = buttons::draw(th, &self.close(), 0, w, 0, 1);
            f.render_widget(Paragraph::new(row), foot(g.footer));
        }
    }

    /// Whether the tap closes the screen.
    fn mouse(&mut self, th: &Theme, m: MouseEvent, area: Rect) -> bool {
        if self.tablet && matches!(m.kind, MouseEventKind::Down(MouseButton::Left)) {
            // no key has to be there: the help and the small card close with a tap too
            if pick::too_small(area) {
                return true;
            }
            if self.pick.help.take().is_some() {
                return false;
            }
            let at = foot(pick::geo(area, &self.pick).footer);
            let (_, places) = buttons::draw(th, &self.close(), 0, usize::from(at.width), 0, 1);
            if m.row == at.y && places.iter().any(|(r, _)| (at.x + r.x..at.x + r.x + r.width).contains(&m.column)) {
                return true;
            }
        }
        let was = self.pick.sel;
        let rows = pick::geo(area, &self.pick).list;
        self.pick.mouse(m, area);
        let tapped = matches!(m.kind, MouseEventKind::Down(MouseButton::Left)) && rows.contains((m.column, m.row).into());
        // below the last row there is none to tap
        let on_row = self.pick.top + usize::from(m.row.saturating_sub(rows.y)) == self.pick.sel;
        match self.chosen() {
            Some(n) if n.only_read() && tapped => self.pick.sel = was,
            Some(Node::Group(g, depth)) if tapped && on_row && self.pick.help.is_none() && !pick::too_small(area) => self.turn(g, depth),
            _ => self.step_off(was),
        }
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
                if s.key(k, area) {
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
