//! The part over the board's list (#3281): the agent the selection is on, with its sign, its name and its branch, a frame
//! that says what it does or asks, and the facts of its folder. Its height comes from the window and the list alone, never
//! from the agent: a longer text takes the rows of the facts, from the last one up. So the list stays where it is while
//! the agent's words change and while the selection moves.

use super::{act, count, dimmed, helped, left_running, needs, oldest, pane_word, row_sign, runs, task_time, time_of, urgent_word};
use crate::behind::{Behind, Kind};
use crate::data::agentid::claude_cmd;
use crate::data::github::{Known, State as Is};
use crate::data::gitsafe::Changes;
use crate::data::pull::Pull;
use crate::data::subagents::{Sub, SubState};
use crate::data::words::{self, Command};
use crate::data::{Pane, State, fleet, fmt_age};
use crate::panel::view::wrap;
use crate::theme::Theme;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};
use unicode_width::UnicodeWidthStr;

/// The rows under the frame: the facts, and the rows of text past the first.
const FACTS: u16 = 4;
/// The most rows of text in the frame.
const TEXT: u16 = 4;
/// The rows of the text while the agent thinks, always as many, as what stands there changes meanwhile.
const THINKS: usize = 2;
/// The rows it always has: the first line, the frame with one row of text, and the line over the list.
const FIXED: u16 = 5;
/// The most rows of all of it.
pub const MOST: u16 = 1 + FIXED + FACTS;
/// The columns before the frame and the facts: the sign and a space.
const IN: u16 = 2;
/// The column of the facts' names, `Changes` and two of air.
const NAMES: usize = 9;

/// The least columns beside the names with which the page of `i` says on an ask's own row where to answer it.
const WHERE: usize = 48;

/// The rows of each part.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// the empty row over the first line, which stays in a low window too
    pub air: bool,
    /// the rows under the frame
    pub facts: u16,
    /// whether one of the facts is the newest commit: the rows of the list don't show it
    pub commit: bool,
}

impl Plan {
    /// What a body of `rows` has room for over a list that asks for `list` rows. In a low one the facts go, from the last
    /// one up. The list gives way only after that. `air`: whether the window has no empty row there already.
    pub fn of(rows: u16, list: u16, air: bool, commit: bool) -> Plan {
        let need = u16::from(air) + FIXED + FACTS;
        let over = need.saturating_add(list).saturating_sub(rows);
        Plan {
            air,
            facts: FACTS.saturating_sub(over),
            commit,
        }
    }

    pub fn rows(&self) -> u16 {
        u16::from(self.air) + FIXED + self.facts
    }

    /// Whether it has all its rows.
    pub fn whole(&self) -> bool {
        self.facts == FACTS
    }
}

/// Whether agent `p` shares its folder or its branch with another of `ps`: then nothing tells whose a change or a commit is.
/// Two repos can have one name, so they are the same only until git has said for both which folder they are.
pub(super) fn shares(p: &Pane, ps: &[Pane]) -> bool {
    let branch = |p: &Pane| (fleet::repo(&p.loc).to_string(), fleet::branch(&p.loc).to_string());
    let own = branch(p);
    let other_repo = |o: &Pane| matches!((&p.work, &o.work), (Some(a), Some(b)) if a.main != b.main);
    ps.iter()
        .filter(|o| o.id != p.id && !o.ended)
        .any(|o| !p.root.is_empty() && o.root == p.root || !own.1.is_empty() && branch(o) == own && !other_repo(o))
}

/// The newest commit of agent `p`: its age and its subject, none where it can't be tied to it.
pub(super) fn commit(p: &Pane, ps: &[Pane], now: u64) -> Option<(u64, String)> {
    let (at, subject) = p.work.as_ref().filter(|_| !shares(p, ps))?.commits.first()?;
    Some((now.saturating_sub(*at), crate::pick::clean(subject)))
}

/// What the frame says.
struct Says {
    word: String,
    color: Color,
    /// the text and, dimmer, what adds to it
    text: String,
    more: String,
    /// the command behind the text, on one row of its own
    command: String,
    /// how many more of its kind there are, which `i` lists
    also: usize,
    /// the age of the oldest of those, where it is worth a word
    oldest: Option<String>,
    /// how many choices `more` names, 0 where it names none
    choices: usize,
    /// the time at the right of its border
    time: String,
}

/// What agent `p` does now, for the panel's `/doing` (#3312): what the board's frame says of it, in rows of `w` columns.
pub(crate) struct Tells {
    /// The word of what it does and its time.
    pub head: Line<'static>,
    pub text: Vec<Line<'static>>,
    /// How many of the rows of `text` hold the question or the reason of one that waits for the person, its choices not
    /// counted. `None` for one that does not wait.
    pub needs: Option<usize>,
    /// What waits or runs beside that.
    pub more: Vec<Line<'static>>,
}

pub(crate) fn tells(p: &Pane, now: u64, w: usize, th: &Theme) -> Tells {
    let meta = Style::new().fg(th.meta);
    let (s, _) = frame(p, now, th);
    let word = Span::styled(s.word.clone(), Style::new().fg(s.color).add_modifier(Modifier::BOLD));
    let n = match s.also {
        0 => None,
        n if s.color == th.needs => Some(waits(n)),
        n => Some(also(n, s.oldest.clone())),
    };
    let beside = beside(p).map(|first| {
        let mut row = vec![Span::styled(format!("{:<NAMES$}", "Runs"), meta)];
        row.extend(in_turn(p, first, now, w.saturating_sub(NAMES), "", th));
        if s.color == th.needs {
            // nothing is as bright as what waits for the person
            row.iter_mut().for_each(|s| s.style = meta);
        }
        Line::from(row)
    });
    Tells {
        head: ends(
            vec![word],
            vec![Span::styled(s.time.clone(), Style::new().fg(time_color(&s, th)))],
            w,
        ),
        text: rows_of(&s, usize::MAX, w, th),
        needs: (s.color == th.needs).then(|| wrap(&s.text, w).len()),
        more: n.map(|n| Line::styled(n, meta)).into_iter().chain(beside).collect(),
    }
}

/// [`says`], with [`unsaid`] where that has no words, which the second tells.
fn frame(p: &Pane, now: u64, th: &Theme) -> (Says, bool) {
    let mut s = says(p, now, th);
    // the words of the turn before would say the opposite of the frame, so `facts` leaves them out too
    let bare = s.text.is_empty() && s.more.is_empty() && s.command.is_empty();
    if bare {
        s.more = unsaid(p).into();
    }
    (s, bare)
}

fn time_color(s: &Says, th: &Theme) -> Color {
    if s.color == th.needs { s.color } else { th.meta }
}

/// That `n` more asks wait.
fn waits(n: usize) -> String {
    format!("{n} more wait{}", if n == 1 { "s" } else { "" })
}

/// The newest of what runs in the background of the turn of `p`.
fn beside(p: &Pane) -> Option<&Behind> {
    p.behind.first().filter(|_| p.state != State::Behind && !p.ended)
}

fn says(p: &Pane, at: u64, th: &Theme) -> Says {
    let age = |s: Option<u64>| s.map(fmt_age).unwrap_or_default();
    let now = |s: Option<u64>| s.map(|s| format!("now, {}", fmt_age(s))).unwrap_or_default();
    let of = |word: &str, color, text: &str, more: &str, time| Says {
        word: word.into(),
        color,
        text: text.into(),
        more: more.into(),
        command: String::new(),
        also: 0,
        oldest: None,
        choices: 0,
        time,
    };
    let runs = p.state == State::Running && !p.ended;
    let rests = if p.calls_back(at) { th.running } else { th.meta };
    match p.state {
        _ if needs(p) => match &p.question {
            Some(q) => Says {
                choices: q.choices.len(),
                also: p.more_asks(),
                ..of(
                    urgent_word(p),
                    th.needs,
                    &q.text,
                    &q.choices.join(&format!(" {} ", th.g.dot)),
                    age(p.since),
                )
            },
            None => Says {
                also: p.more_asks(),
                ..of(urgent_word(p), th.needs, &p.msg, "", age(p.since))
            },
        },
        State::Error if !p.ended => of(urgent_word(p), th.needs, &p.msg, "", age(p.since)),
        _ if runs && !p.commands.is_empty() => {
            let c = &p.commands[0];
            Says {
                command: c.line.clone(),
                also: p.commands.len() - 1,
                ..of(act(p), th.running, &c.desc, "", now(since(c, at)))
            }
        }
        _ if runs && helped(p) => of(act(p), th.running, &helpers(p), "", now(p.doing_since)),
        _ if runs && p.doing_runs => of(act(p), th.running, &p.doing, "", now(p.doing_since)),
        _ if runs => of(act(p), th.running, "", "", now(p.idle_since)),
        State::Behind if !p.ended => {
            let (what, also) = left_running(p).unwrap_or_default();
            let c = p.behind.first().and_then(|b| p.command_of(b));
            let time = p.behind.first().map_or(String::new(), |b| task_time(b, at));
            let word = match p.behind.first().map(|b| b.kind) {
                Some(Kind::Shell) => "Runs in the background",
                Some(Kind::Agent | Kind::Child | Kind::Call) => "Waits for a subagent",
                Some(Kind::Teammate) => "Waits for a teammate",
                Some(Kind::Monitor) => "Waits for a monitor",
                Some(Kind::Workflow) => "Waits for a workflow",
                Some(Kind::More) | None => "Still runs",
            };
            Says {
                command: c.map(|c| c.line.clone()).unwrap_or_default(),
                also,
                oldest: oldest(p, at),
                ..of(word, th.behind, c.map_or(&what, |c| &c.desc), "", time)
            }
        }
        _ if p.said_all.is_empty() => of(pane_word(p), rests, "", "", age(p.since)),
        _ => of("Said", rests, &p.said_all, "", age(p.since)),
    }
}

/// What the frame says of `p` where the last action has no words: in grey, what it said last in this turn, else why there is
/// nothing. Empty when nobody can tell.
fn unsaid(p: &Pane) -> &str {
    // a claude that was just started has no state yet either
    let claude = claude_cmd(&p.cmd) || !p.claude.is_empty();
    match () {
        _ if p.other || p.state == State::Unknown && !claude => "Cockpit can't see what it does.",
        _ => match p.said_now.as_deref() {
            Some("") => "It has said nothing yet.",
            said => said.unwrap_or_default(),
        },
    }
}

/// The seconds since the agent's call for `c`, at `now`.
fn since(c: &Command, now: u64) -> Option<u64> {
    c.at.map(|at| now.saturating_sub(at))
}

/// A command as every row shows it.
fn shell(line: &str) -> String {
    format!("$ {line}")
}

/// How many subagents of `p` work, and on what.
fn helpers(p: &Pane) -> String {
    let n = p.subs_running();
    let on: Vec<&str> = p
        .subs
        .iter()
        .filter(|s| s.state == SubState::Running)
        .map(|s| s.desc.as_str())
        .collect();
    let many = format!("{n} subagent{}", if n == 1 { "" } else { "s" });
    if on.is_empty() {
        many
    } else {
        format!("{many}: {}", on.join(", "))
    }
}

/// The rows of the frame, at most `most` of `w` columns: the text, then what adds to it in the rows that are left. A command
/// has the last one, but not the place of a text that has only one.
fn rows_of(s: &Says, most: usize, w: usize, th: &Theme) -> Vec<Line<'static>> {
    let mut out: Vec<Line> = vec![];
    let command = !s.command.is_empty() && (most > 1 || s.text.is_empty());
    let most = most - usize::from(command);
    for (text, color) in [(&s.text, th.value), (&s.more, th.meta)] {
        let room = most - out.len();
        if text.is_empty() || room == 0 {
            continue;
        }
        let mut rows = wrap(text, w);
        if rows.len() > room {
            let rest = rows.split_off(room - 1).join(" ");
            rows.push(th.g.trunc(&rest, w));
        }
        out.extend(rows.into_iter().map(|r| Line::styled(r, Style::new().fg(color))));
    }
    if command {
        out.push(Line::styled(th.g.trunc(&shell(&s.command), w), Style::new().fg(th.meta)));
    }
    if out.is_empty() {
        out.push(Line::default());
    }
    out
}

/// `path` with `~` for the home folder.
fn short(path: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let path = match path.strip_prefix(&home).filter(|r| !home.is_empty() && r.starts_with('/')) {
        Some(rest) => format!("~{rest}"),
        None => path.into(),
    };
    crate::pick::clean(&path)
}

/// The number of agent `p`'s session, as the go keys have it, and its name, in `w` columns.
fn session(p: &Pane, w: usize, th: &Theme) -> Vec<Span<'static>> {
    let num = p.session_num.map(|n| format!("{n}  ")).unwrap_or_default();
    let name = th.g.trunc(super::session(p), w.saturating_sub(num.width()));
    vec![
        Span::styled(num, Style::new().fg(th.accent)),
        Span::styled(name, Style::new().fg(th.value)),
    ]
}

/// The least the numbers leave of a folder's path.
const FOLDER_MIN: usize = 12;

/// The folder agent `p` works in: its repo's, else its own. Empty when it has none.
fn dir(p: &Pane) -> String {
    short(if p.root.is_empty() { &p.dir } else { &p.root })
}

/// Where agent `p` works, in `w` columns: its folder's path. In a worktree its project, and `  wk/` with the folder's name,
/// which stays whole as long as it fits.
fn folder(p: &Pane, w: usize, th: &Theme) -> Vec<Span<'static>> {
    let value = Style::new().fg(th.value);
    let tree = match fleet::worktree(&p.loc) {
        "" => return vec![Span::styled(th.g.trunc_left(&dir(p), w), value)],
        tree => th.g.trunc(&crate::pick::clean(&format!("  wk/{tree}")), w),
    };
    let project = th.g.trunc(&crate::pick::clean(fleet::repo(&p.loc)), w - tree.width());
    vec![Span::styled(project, value), Span::styled(tree, Style::new().fg(th.meta))]
}

/// `left` with `right` at the end of `w` columns.
fn ends(mut left: Vec<Span<'static>>, right: Vec<Span<'static>>, w: usize) -> Line<'static> {
    let width = |s: &[Span]| s.iter().map(Span::width).sum::<usize>();
    left.push(Span::raw(" ".repeat(w.saturating_sub(width(&left) + width(&right)))));
    left.extend(right);
    Line::from(left)
}

/// What the newest of the work in the background of a turn is, how many more there are with the age of the oldest where it has
/// room, before the `key` that lists them where there is one, and its time at the end of `w` columns.
fn in_turn(p: &Pane, first: &Behind, now: u64, w: usize, key: &'static str, th: &Theme) -> Vec<Span<'static>> {
    let meta = Style::new().fg(th.meta);
    let time = task_time(first, now);
    let n = p.behind.iter().skip(1).map(count).sum::<usize>();
    let more = |oldest: Option<String>| match n {
        0 => String::new(),
        n if key.is_empty() => format!("  {}", also(n, oldest)),
        n => format!("  {}, ", also(n, oldest)),
    };
    let key = if n == 0 { "" } else { key };
    let time = in_background(first, time, w, th);
    let what = p.command_of(first).map_or_else(|| runs(p, first), |c| shell(&c.line));
    let whole = more(oldest(p, now));
    let more = if what.width() + whole.width() + key.len() + time.width() + 2 <= w {
        whole
    } else {
        more(None)
    };
    let what = th.g.trunc(&what, w.saturating_sub(more.width() + key.len() + time.width() + 2));
    let left = vec![
        Span::styled(what, Style::new().fg(th.value)),
        Span::styled(more, meta),
        Span::styled(key, Style::new().fg(th.accent)),
    ];
    ends(left, vec![Span::styled(time, meta)], w).spans
}

/// That there are `n` more, and the age of the `oldest` of them.
fn also(n: usize, oldest: Option<String>) -> String {
    let n = format!("{n} more");
    oldest.map_or(n.clone(), |o| format!("{n}, {o}"))
}

/// The `time` of what runs beside or behind a turn, and that it runs in the background for a command. Where a text of `w`
/// columns has no room for the words, the sign says it.
fn in_background(b: &Behind, time: String, w: usize, th: &Theme) -> String {
    match b.kind {
        Kind::Shell if w < 60 => format!("{}  {time}", th.g.act(crate::theme::BACKGROUND)),
        Kind::Shell => format!("in the background  {time}"),
        _ => time,
    }
}

/// The facts of agent `p`, each a row of `w` columns, the ones that matter most first: messages that wait, its session, its folder, what runs in the
/// background of its turn, what it changed, its newest commit where `plan` has it, its task, and its last words where the frame doesn't `say` them.
/// `shown` is the pull request on the first line, which its own numbers leave out.
#[allow(clippy::too_many_arguments)]
fn facts(p: &Pane, ps: &[Pane], plan: Plan, now: u64, w: usize, say: bool, shown: Option<&Pull>, th: &Theme) -> Vec<Line<'static>> {
    let meta = Style::new().fg(th.meta);
    let name = |n: &str| Span::styled(format!("{n:<NAMES$}"), meta);
    let room = w.saturating_sub(NAMES);
    let mut out = vec![];
    if let Some((n, by)) = super::mail(p) {
        out.push(Line::from(vec![
            name("Unread"),
            Span::styled(th.g.trunc(&format!("{n}, {by}"), room), Style::new().fg(th.behind)),
        ]));
    }
    out.push(Line::from([vec![name("Session")], session(p, room, th)].concat()));
    if !dir(p).is_empty() {
        // the issues go first, then the word of the open ones, then the path is cut, and then the numbers go from the last on
        let whole = folder(p, room, th).iter().map(Span::width).sum::<usize>();
        let forms = numbers(p, shown, now);
        let some = forms
            .iter()
            .map(|all| (whole, all))
            .find(|(f, all)| f + all.concat().width() <= room);
        let some = some.map(|(_, all)| all.concat()).unwrap_or_else(|| {
            let all = &forms[forms.len() - 1];
            let some = (1..=all.len()).rev().map(|n| all[..n].concat());
            some.into_iter()
                .find(|s| whole.min(FOLDER_MIN) + s.width() <= room)
                .unwrap_or_default()
        });
        let folder = folder(p, room - some.width(), th);
        out.push(Line::from([vec![name("Folder")], folder, vec![Span::styled(some, meta)]].concat()));
    }
    if let Some(first) = beside(p) {
        let mut row = vec![name("Runs")];
        row.extend(in_turn(p, first, now, room, "i", th));
        out.push(Line::from(row));
    }
    // git is read after the first rows are drawn: its rows are kept until then, so that nothing moves when it answers
    if p.work.is_none() && !p.root.is_empty() {
        out.resize(usize::from(FACTS), Line::default());
        return out;
    }
    let work = p.work.as_ref().filter(|_| !shares(p, ps));
    if let Some(c) = work.and_then(|w| w.changes.as_ref()).filter(|c| c.files > 0) {
        let mut row = vec![
            name("Changes"),
            Span::styled(
                format!("{} file{}  ", c.files, if c.files == 1 { "" } else { "s" }),
                Style::new().fg(th.value),
            ),
            Span::styled(format!("+{}", c.added), Style::new().fg(th.running)),
            Span::styled(format!(" -{}  ", c.deleted), Style::new().fg(th.needs)),
        ];
        let used: usize = row.iter().map(Span::width).sum();
        row.push(Span::styled(names(c, w.saturating_sub(used)), meta));
        out.push(Line::from(row));
    }
    if let Some((age, subject)) = commit(p, ps, now).filter(|_| plan.commit) {
        let age = fmt_age(age);
        let subject = th.g.trunc(&subject, room.saturating_sub(age.len() + 2));
        let subject = Span::styled(subject, Style::new().fg(th.value));
        out.push(ends(vec![name("Commit"), subject], vec![Span::styled(age, meta)], w));
    }
    for (what, text) in [("Task", p.desc.as_str()), ("Said", if say { "" } else { &p.said })] {
        if !text.is_empty() {
            out.push(Line::from(vec![
                name(what),
                Span::styled(th.g.trunc(text, room), Style::new().fg(th.value)),
            ]));
        }
    }
    out
}

/// The names of the files in `c` in `w` columns, those that changed most first: as many as fit, and how many more there are.
fn names(c: &Changes, w: usize) -> String {
    let (mut line, mut fits) = (String::new(), String::new());
    for (n, (path, ..)) in c.most.iter().enumerate() {
        if n > 0 {
            line.push_str(", ");
        }
        line.push_str(&crate::pick::clean(path.rsplit('/').next().unwrap_or("")));
        if line.width() > w {
            break;
        }
        let said = match c.files - n - 1 {
            0 => line.clone(),
            more => format!("{line} and {more} more"),
        };
        if said.width() <= w {
            fits = said;
        }
    }
    fits
}

/// Draws the top for agent `p` in `at`, with the parts of `plan`. `line` is `at` with the window's margins, for the line
/// under it, and `now` is the clock in epoch seconds. `beside`: the choices of its question stand in the box beside it.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(f: &mut Frame, at: Rect, p: &Pane, ps: &[Pane], plan: Plan, beside: bool, now: u64, th: &Theme) {
    let row = |y: u16, h: u16| Rect { y, height: h, ..at };
    let inside = |r: Rect| Rect {
        x: r.x + IN,
        width: r.width.saturating_sub(IN),
        ..r
    };
    let (mut s, bare) = frame(p, now, th);
    if beside {
        (s.more, s.choices) = (String::new(), 0);
    }
    let w = usize::from(inside(at).width).saturating_sub(4);
    let mut most = usize::from((1 + plan.facts).min(TEXT));
    let thinks = bare && p.state == State::Running && !p.ended;
    if thinks {
        most = most.min(THINKS);
    }
    // the question comes first, and choices that don't all fit under it are only counted
    let counted = s.choices > 0 && wrap(&s.text, w).len() + wrap(&s.more, w).len() > most;
    if counted {
        s.more.clear();
    }
    let mut text = rows_of(&s, most, w, th);
    if thinks {
        text.resize(most, Line::default());
    }
    let h = text.len() as u16 + 2;
    // what the text leaves of the facts. A row that has nothing true to say stands empty over the first line
    let room = plan.facts + 3 - h;
    let (line, shown) = first(p, now, usize::from(at.width), None, th);
    let mut rows = facts(p, ps, plan, now, usize::from(inside(at).width), bare || s.word == "Said", shown, th);
    rows.truncate(room.into());
    let facts_h = rows.len() as u16;
    let who = at.y + u16::from(plan.air) + room - facts_h;
    let frame = inside(row(who + 1, h));
    f.render_widget(Paragraph::new(rows), inside(row(frame.bottom(), facts_h)));

    let color = Style::new().fg(s.color);
    let time_c = time_color(&s, th);
    let mut block = Block::bordered()
        .border_set(th.g.round)
        .border_style(color)
        .title(Line::styled(format!(" {} ", s.word), color.add_modifier(Modifier::BOLD)));
    if !s.time.is_empty() {
        block = block.title(Line::styled(format!(" {} ", s.time), Style::new().fg(time_c)).right_aligned());
    }
    if counted || s.also > 0 {
        let choices = |n: usize| format!("{n} choice{}, ", if n == 1 { "" } else { "s" });
        let n = match s.also {
            0 => choices(s.choices),
            n if s.color == th.needs => {
                let waits = waits(n) + ", ";
                let both = if counted { choices(s.choices) + &waits } else { waits.clone() };
                // the corners, and a space at each end with the key
                if both.width() + 5 > frame.width.into() { waits } else { both }
            }
            n => also(n, s.oldest) + ", ",
        };
        let said = vec![
            Span::styled(format!(" {n}"), Style::new().fg(th.meta)),
            Span::styled("i ", Style::new().fg(th.accent)),
        ];
        block = block.title_bottom(Line::from(said).right_aligned());
    }
    let inner = block.inner(frame);
    f.render_widget(block, frame);
    f.render_widget(
        Paragraph::new(text),
        Rect {
            x: inner.x + 1,
            width: inner.width.saturating_sub(2),
            ..inner
        },
    );
    f.render_widget(line, row(who, 1));
}

/// The pull request of the branch agent `p` is on, unless GitHub says that it is no more open.
pub(super) fn open_pull(p: &Pane) -> Option<&Pull> {
    let (pull, known) = p.github.pull.as_ref()?;
    known.as_ref().is_none_or(|k| k.state == Is::Open).then_some(pull)
}

/// The number `name` with what is known of it, the longest form first: `#12 open, closes #3`, `#12 open`, `#12`. A merged or
/// closed one keeps its word, so that it never looks open.
fn states(name: &str, known: Option<&Known>) -> Vec<String> {
    let Some(k) = known else { return vec![name.into()] };
    let word = format!("{name} {}", k.state.word());
    match k.state {
        Is::Open if k.closes.is_empty() => vec![word, name.into()],
        Is::Open => vec![format!("{word}, closes {}", k.closes.join(" ")), word, name.into()],
        _ => vec![word],
    }
}

/// What is known of the number that agent `p` gave as `word`.
fn own<'a>(p: &'a Pane, word: &str) -> Option<&'a Known> {
    p.github.own.iter().find(|(w, _)| w == word).map(|(_, k)| k)
}

/// How old what is known of agent `p`'s numbers is, when GitHub gave no new answer.
fn age(p: &Pane, known: Option<&Known>, now: u64) -> Option<String> {
    let k = known.filter(|_| p.github.silent.is_some())?;
    Some(format!(", as of {} ago", fmt_age(now.saturating_sub(k.at))))
}

/// The PR and issue numbers that agent `p` named itself, without the pull request that is `shown` beside them, in the forms
/// of [`states`], the longest first. An old `open` stands with its age or not at all.
fn numbers(p: &Pane, shown: Option<&Pull>, now: u64) -> Vec<Vec<String>> {
    let all = p.numbers.as_ref().map(|n| n.names(shown)).unwrap_or_default();
    let Some(oldest) = all.iter().filter_map(|(_, w)| own(p, w)).min_by_key(|k| k.at) else {
        let gap = |i: usize| if i == 0 { "  " } else { " " };
        return vec![all.iter().enumerate().map(|(i, (name, _))| format!("{}{name}", gap(i))).collect()];
    };
    let forms: Vec<Vec<String>> = all.iter().map(|(name, w)| states(name, own(p, w))).collect();
    let form = |i: usize| -> Vec<String> { forms.iter().map(|f| format!("  {}", f[i.min(f.len() - 1)])).collect() };
    match age(p, Some(oldest), now) {
        Some(age) => {
            let mut old = form(0);
            old.extend([age]);
            vec![old, form(2)]
        }
        None => vec![form(0), form(1), form(2)],
    }
}

/// The first line: the sign, the name, whether it waits for you or you have not seen its answer, and at the right `word`, or the account and the branch with
/// its pull request, and that pull request where it has room. The branch is cut first, then the pull request goes.
pub(super) fn first<'a>(p: &'a Pane, now: u64, w: usize, word: Option<&str>, th: &Theme) -> (Line<'static>, Option<&'a Pull>) {
    let g = &th.g;
    let (sign, sign_c) = row_sign(th, p, now);
    let (waits, waits_c) = match () {
        _ if needs(p) => (format!(" {} waits for you", g.dot), th.needs),
        _ if p.calls_back(now) => (format!(" {} done, not seen", g.dot), th.running),
        _ => (String::new(), th.meta),
    };
    let account = super::account(p).filter(|_| word.is_none()).unwrap_or_default();
    let account = g.trunc(&account, crate::fleet::accounts_pick::NAME_MAX);
    let used = sign.width() + 1 + waits.width() + account.width() + if account.is_empty() { 0 } else { 2 };
    let name = g.trunc(&p.full_label().name(g), w.saturating_sub(used));
    let left = w.saturating_sub(used + name.width() + 2);
    let mut shown = None;
    let branch = if left < super::BRANCH_MIN {
        String::new()
    } else {
        let name = word.unwrap_or(fleet::branch(&p.loc));
        let least = name.width().min(super::BRANCH_MIN);
        let pull = p.github.pull.as_ref().filter(|_| word.is_none());
        let end = pull.and_then(|(n, known)| {
            let mut forms = states(&n.name(), known.as_ref());
            if let Some(age) = age(p, known.as_ref(), now) {
                forms = vec![format!("{}{age}", forms[0]), forms[forms.len() - 1].clone()];
            }
            // the branch is cut before the number goes, and not for what is known of an open one
            let last = forms.len() - 1;
            let fits = |i: usize, f: &str| if i < last { name.width() } else { least } + 1 + f.width() <= left;
            let (_, end) = forms.into_iter().enumerate().find(|(i, f)| fits(*i, f))?;
            shown = Some(n);
            Some(format!(" {end}"))
        });
        let end = end.unwrap_or_default();
        g.trunc_middle(name, left - end.width()) + &end
    };
    let branch = match (account.as_str(), branch.as_str()) {
        ("", _) | (_, "") => account + &branch,
        _ => format!("{account}  {branch}"),
    };
    let name_c = if dimmed(p) && !p.calls_back(now) { th.meta } else { th.value };
    let line = ends(
        vec![
            Span::styled(format!("{sign} "), sign_c),
            Span::styled(name, Style::new().fg(name_c).add_modifier(Modifier::BOLD)),
            Span::styled(waits, Style::new().fg(waits_c)),
        ],
        vec![Span::styled(branch, Style::new().fg(th.meta))],
        w,
    );
    (line, shown)
}

/// The files that [`details`] lists one by one.
const FILES: usize = 5;

/// The first line of the page of `i`: the sign, the name, the project, and what the agent is, with for how long.
pub(super) fn title(p: &Pane, now: u64, w: usize, th: &Theme) -> Line<'static> {
    let g = &th.g;
    let (sign, sign_c) = row_sign(th, p, now);
    let state = match p.state {
        _ if p.ended => pane_word(p),
        State::NeedsInput => "waits for you",
        State::Running if p.quiet_at.is_some() => "quiet",
        State::Behind => "finished",
        _ => pane_word(p),
    };
    let age = Some(time_of(p, now))
        .filter(|t| !t.is_empty())
        .map(|t| format!(", {t}"))
        .unwrap_or_default();
    let name = p.full_label().name(g);
    let rest = format!(" {0} {1} {0} {state}{age}", g.dot, super::place_of(p).0);
    let rest = g.trunc(&rest, w.saturating_sub(sign.width() + 1 + name.width()));
    let meta = if needs(p) { th.needs } else { th.meta };
    Line::from(vec![
        Span::styled(format!("{sign} "), sign_c),
        Span::styled(name, Style::new().fg(th.value).add_modifier(Modifier::BOLD)),
        Span::styled(rest, Style::new().fg(meta)),
    ])
}

/// All of what the board knows of agent `p`, in rows of `w` columns: the page of `i`, under the agent's first line.
pub(super) fn details(p: &Pane, ps: &[Pane], now: u64, w: usize, th: &Theme) -> Vec<Line<'static>> {
    let g = &th.g;
    let (meta, value) = (Style::new().fg(th.meta), Style::new().fg(th.value));
    let head = |n: &str, style: Style| Span::styled(format!("{n:<NAMES$}"), style);
    let room = w.saturating_sub(NAMES);
    let mut out = vec![];
    // `name`, then the rows, the first beside it
    let part = |out: &mut Vec<Line<'static>>, name: Span<'static>, rows: Vec<Line<'static>>| {
        let mut name = Some(name);
        for row in rows {
            let first = name.take().unwrap_or_else(|| Span::raw(" ".repeat(NAMES)));
            out.push(Line::from([vec![first], row.spans].concat()));
        }
    };
    let text = |t: &str, style: Style| {
        wrap(t, room)
            .into_iter()
            .map(|r| Line::from(Span::styled(r, style)))
            .collect::<Vec<_>>()
    };
    if let Some(name) = super::account(p) {
        let rows = text(&format!("{name}  {}", p.account_more), value);
        part(&mut out, head("Account", meta), rows);
    }
    if !p.desc.is_empty() {
        part(&mut out, head("Task", meta), text(&p.desc, value));
    }
    // what runs: its words, or all of its command, with its time, then the command behind the words
    let running = |c: Option<&Command>, words: String, time: String| {
        let (first, behind) = match c {
            Some(c) if c.desc.is_empty() => (shell(&c.whole), None),
            Some(c) => (c.desc.clone(), Some(shell(&c.whole))),
            None => (words, None),
        };
        let mut rows = wrap(&first, room.saturating_sub(time.width() + 2)).into_iter();
        let first = vec![Span::styled(rows.next().unwrap_or_default(), value)];
        let mut out = vec![ends(first, vec![Span::styled(time, meta)], room)];
        out.extend(rows.map(|r| Line::from(Span::styled(r, value))));
        out.extend(behind.iter().flat_map(|b| text(b, meta)));
        out
    };
    let s = says(p, now, th);
    let rests = p.state == State::Behind && !p.ended;
    if !p.commands.is_empty() && p.state == State::Running && !p.ended {
        let rows = p.commands.iter().flat_map(|c| {
            let time = since(c, now).map(|s| format!("now, {}", fmt_age(s)));
            running(Some(c), String::new(), time.unwrap_or_default())
        });
        part(
            &mut out,
            head(&s.word, Style::new().fg(s.color).add_modifier(Modifier::BOLD)),
            rows.collect(),
        );
    } else if needs(p) {
        let none = [words::Wait {
            shown: true,
            ..Default::default()
        }];
        for a in if p.waits.is_empty() { &none } else { &p.waits[..] } {
            let (word, what) = match a.shown {
                true => (s.word.as_str(), s.text.as_str()),
                false => (if a.permit() { "Allow?" } else { "Asks" }, a.text.as_str()),
            };
            let to = Span::styled(
                if a.shown && p.answers {
                    "answer on the board"
                } else {
                    "answer in its pane"
                },
                meta,
            );
            let beside = room >= WHERE;
            let mut rows = text(what, value);
            if beside {
                let mut all = wrap(what, room - to.width() - 2).into_iter();
                let first = Span::styled(all.next().unwrap_or_default(), value);
                rows = vec![ends(vec![first], vec![to.clone()], room)];
                rows.extend(all.map(|r| Line::from(Span::styled(r, value))));
            }
            if a.shown && !s.more.is_empty() {
                rows.extend(text(&s.more, meta));
            }
            if !beside {
                rows.push(Line::from(to));
            }
            part(&mut out, head(word, Style::new().fg(s.color).add_modifier(Modifier::BOLD)), rows);
        }
    } else if !rests && s.word != "Said" {
        let time = Span::styled(s.time.clone(), if s.color == th.needs { Style::new().fg(s.color) } else { meta });
        let mut rows = wrap(&s.text, room.saturating_sub(time.width() + 2)).into_iter();
        let first = Span::styled(rows.next().unwrap_or_default(), value);
        let mut rows: Vec<Line> = rows.map(|r| Line::from(Span::styled(r, value))).collect();
        rows.insert(0, ends(vec![first], vec![time], room));
        // the choices of a question, or the command behind the agent's words
        let behind = if p.doing_runs { p.doing_more.as_str() } else { "" };
        for more in [s.more.as_str(), behind].into_iter().filter(|m| !m.is_empty()) {
            rows.extend(text(more, meta));
        }
        part(&mut out, head(&s.word, Style::new().fg(s.color).add_modifier(Modifier::BOLD)), rows);
    }
    if !p.ended {
        let rows = p.behind.iter().flat_map(|b| {
            let words = if b.kind == Kind::More {
                format!("{} more", b.words)
            } else {
                runs(p, b)
            };
            running(p.command_of(b), words, in_background(b, task_time(b, now), room, th))
        });
        part(
            &mut out,
            head("Runs", Style::new().fg(th.behind).add_modifier(Modifier::BOLD)),
            rows.collect(),
        );
    }
    let (old, subs): (Vec<&Sub>, Vec<&Sub>) = p
        .subs
        .iter()
        .partition(|s| matches!(s.state, SubState::Done | SubState::EndUnknown));
    let mut rows: Vec<Line> = subs.iter().map(|s| helper(s, p, now, room, th)).collect();
    if !old.is_empty() {
        rows.push(Line::from(Span::styled(format!("{} done", old.len()), meta)));
    }
    if !rows.is_empty() {
        part(&mut out, head("Agents", meta), rows);
    }
    out.push(Line::default());
    let branch = crate::pick::clean(fleet::branch(&p.loc));
    if !branch.is_empty() {
        let pull = p.github.pull.as_ref();
        let pull = pull.map_or(String::new(), |(n, known)| format!(" {}", states(&n.name(), known.as_ref())[0]));
        part(&mut out, head("Branch", meta), text(&(branch + &pull), value));
    }
    part(&mut out, head("Session", meta), vec![Line::from(session(p, room, th))]);
    if !dir(p).is_empty() {
        let mut rows = vec![Line::from(folder(p, room, th))];
        if !fleet::worktree(&p.loc).is_empty() {
            rows.extend(text(&dir(p), meta));
        }
        part(&mut out, head("Folder", meta), rows);
    }
    let all = p.numbers.as_ref().map(|n| n.names(None)).unwrap_or_default();
    if all.iter().any(|(_, w)| own(p, w).is_some()) {
        let rows = all.iter().flat_map(|(name, w)| text(&states(name, own(p, w))[0], value));
        part(&mut out, head("Numbers", meta), rows.collect());
    } else if !all.is_empty() {
        let all: Vec<&str> = all.iter().map(|(name, _)| name.as_str()).collect();
        part(&mut out, head("Numbers", meta), text(&all.join(" "), value));
    }
    if let Some(why) = p.github.silent.filter(|_| !all.is_empty() || p.github.pull.is_some()) {
        let known = p.github.own.iter().map(|(_, k)| k);
        let known = known.chain(p.github.pull.as_ref().and_then(|(_, k)| k.as_ref()));
        let age = age(p, known.min_by_key(|k| k.at), now).unwrap_or_default();
        part(&mut out, head("GitHub", meta), text(&format!("{}{age}", why.words()), meta));
    }
    let work = p.work.as_ref().filter(|_| !shares(p, ps));
    if shares(p, ps) {
        part(
            &mut out,
            head("Changes", meta),
            text(
                "Another agent works in the same folder or on the same branch, so nothing tells whose they are.",
                meta,
            ),
        );
    }
    let counts = |a: u64, d: u64| {
        [
            Span::styled(format!("  +{a}"), Style::new().fg(th.running)),
            Span::styled(format!(" -{d}"), Style::new().fg(th.needs)),
        ]
    };
    if let Some(c) = work.and_then(|w| w.changes.as_ref()).filter(|c| c.files > 0) {
        let files = |n: usize| format!("{n} file{}", if n == 1 { "" } else { "s" });
        let mut first = vec![Span::styled(files(c.files), value)];
        first.extend(counts(c.added, c.deleted));
        if c.loose > 0 {
            first.push(Span::styled(format!(", {} not committed", files(c.loose)), meta));
        }
        let mut rows = vec![Line::from(first)];
        for (name, a, d) in c.most.iter().take(FILES) {
            let counts = counts(*a, *d);
            let left = room.saturating_sub(counts.iter().map(Span::width).sum());
            let name = Span::styled(g.trunc_left(&crate::pick::clean(name), left), value);
            rows.push(Line::from([vec![name], counts.to_vec()].concat()));
        }
        if c.files > FILES {
            rows.push(Line::from(Span::styled(
                format!("{} more, r shows them all", c.files - FILES),
                meta,
            )));
        }
        part(&mut out, head("Changes", meta), rows);
    }
    let commits = work.map(|w| w.commits.as_slice()).unwrap_or_default();
    let rows = commits.iter().map(|(at, subject)| {
        let age = fmt_age(now.saturating_sub(*at));
        let subject = g.trunc(&crate::pick::clean(subject), room.saturating_sub(age.len() + 2));
        ends(vec![Span::styled(subject, value)], vec![Span::styled(age, meta)], room)
    });
    part(
        &mut out,
        head(if commits.len() == 1 { "Commit" } else { "Commits" }, meta),
        rows.collect(),
    );
    if !p.said_all.is_empty() {
        out.push(Line::default());
        part(&mut out, head("Said", meta), text(&p.said_all, value));
    }
    out
}

/// The row of subagent `s` in `w` columns: its state where it doesn't work, what it does, and for how long.
fn helper(s: &Sub, p: &Pane, now: u64, w: usize, th: &Theme) -> Line<'static> {
    let runs = s.state == SubState::Running && !p.ended;
    let (word, color, at) = match s.state {
        _ if runs => ("", th.value, s.resumed_at.or(s.started)),
        SubState::Failed => ("failed: ", th.needs, s.finished_at),
        SubState::Stopped => ("stopped: ", th.meta, s.finished_at),
        _ => ("waits: ", th.meta, s.active_at),
    };
    let age = at.map(|t| fmt_age(now.saturating_sub(t))).unwrap_or_default();
    let text = th.g.trunc(&format!("{word}{}", s.desc), w.saturating_sub(age.len() + 2));
    ends(
        vec![Span::styled(text, Style::new().fg(color))],
        vec![Span::styled(age, Style::new().fg(th.meta))],
        w,
    )
}
