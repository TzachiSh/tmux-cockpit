//! The info screen (#252): what the plugin knows about one pane, in the order
//! you ask it. `cockpit-tui info %N` runs it alone in a popup (prefix i); the
//! board draws the same screen as an overlay over the selected tile. It is not
//! a text-entry screen, so esc and q both close it.
use crate::chrome;
use crate::data::info::{BaseRead, Facts, gather};
use crate::data::{Label, State, fmt_age};
use crate::panel::view::wrap;
use crate::theme::{Glyphs, Theme};
use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

/// The label column: `description` is the longest word, and a space after it.
const LABEL_W: usize = 12;
/// Narrower than this the label column eats the value.
pub const MIN_W: u16 = 40;
pub const MIN_H: u16 = 8;

pub struct Screen {
    pub facts: Result<Facts, String>,
    pub top: usize,
    /// the `?` help's scroll offset while it is open
    pub help: Option<usize>,
}

pub enum Out {
    Stay,
    Close,
}

impl Screen {
    pub fn open(pane: &str) -> Self {
        Self::of(gather(pane))
    }

    pub fn of(facts: Result<Facts, String>) -> Self {
        Self { facts, top: 0, help: None }
    }
}

/// The label of the row that starts with the state's mark.
const STATE: &str = "state";

fn state_of(x: &Facts) -> Option<State> {
    Some(x.state.parse().unwrap_or_default()).filter(|s| *s != State::Unknown)
}

/// `label value` rows, a long value wrapped under its own column. `script`: in the words of [`text`], which stay as
/// they are for the scripts that read them, and else in the screen's.
fn rows(x: &Facts, g: &Glyphs, w: usize, script: bool) -> Vec<(String, String)> {
    let mut r: Vec<(&str, String)> = vec![("pane", format!("{}  {}  ({})", x.id, x.wher, x.cmd))];
    if x.desc != x.title {
        r.push(("description", x.desc.clone()));
    }
    r.push(("folder", x.cwd.clone()));
    if let Some(d) = &x.dir {
        let note = if x.dir_missing { "@cockpit_dir, missing" } else { "@cockpit_dir" };
        r.push(("set to", format!("{d}  ({note})")));
    }
    // #1355: the work dir the board uses (#452), and where it comes from
    if !x.work.is_empty() {
        let source = if script { x.source.as_str() } else { x.source.said() };
        r.push(("works in", format!("{}  ({source})", crate::pick::clean(&x.work))));
    }
    if let Some(p) = &x.project {
        r.push(("project", p.clone()));
    }
    r.push(("repo", x.root.clone()));
    if let Some(b) = &x.branch {
        r.push(("branch", b.clone()));
    }
    // what is not there has no row
    let joined = |parts: [&str; 2]| {
        let parts: Vec<&str> = parts.into_iter().filter(|p| !p.is_empty()).collect();
        parts.join(&format!("  {} ", g.dot))
    };
    let state = match state_of(x) {
        _ if script && !x.state.is_empty() => x.state.clone(),
        // the mark stands in the first of the blanks
        Some(s) => format!("  {}", crate::board::state_word(s)),
        None if x.other => crate::board::NO_STATE.into(),
        None => String::new(),
    };
    r.push((STATE, joined([&state, &x.msg])));
    if !x.choices.is_empty() {
        r.push(("choices", x.choices.join(&format!(" {} ", g.dot))));
    }
    if let Some((name, id)) = &x.job {
        r.push(("job", format!("{name}  (@cockpit_job {id})")));
    }
    for d in &x.doing {
        let age = |pre: &str| d.age.map(|a| format!(" ({pre}{})", fmt_age(a))).unwrap_or_default();
        match d.kind.as_str() {
            "doing" => r.push(("doing", format!("{}{}", d.text, age("since ")))),
            "said" => r.push(("said", d.text.clone())),
            _ => r.push(("asked", format!("{}{}", d.text, age("")))),
        }
    }
    if let Some(why) = x.unlisted {
        r.push(("doing", format!("not known: {why}")));
    }
    if x.agent && !x.other {
        r.push(("ask it", "/btw <question> in the pane (answers while it works)".into()));
    }
    let queued = match x.queued.as_str() {
        "" => String::new(),
        q => format!("queued: {q}"),
    };
    r.push(("review", joined([&x.review, &queued])));
    let base = if script { "base" } else { "changes" };
    match &x.base {
        BaseRead::Base(b) => r.push((base, format!("{}  ({})", b.label, b.rev.chars().take(10).collect::<String>()))),
        BaseRead::Failed => r.push((base, "git could not read the review base".into())),
        BaseRead::TimedOut(wait) => r.push((base, crate::data::gitsafe::timed_out(*wait))),
        BaseRead::WaitFailed(why) => r.push((base, why.clone())),
        BaseRead::Absent => {}
    }
    r.push((if script { "session" } else { "chat id" }, x.sid.clone()));
    r.push(("title", x.title.clone()));
    r.push(("cockpit", x.tui[usize::from(script)].clone()));
    if let Some((d, unsent, delivered)) = &x.rev_dir {
        r.push(("reviews in", d.clone()));
        let mut says = format!("{unsent} not sent {} {delivered} delivered", g.dot);
        // the review offers Approve only with none left to send
        if *unsent == 0 {
            says += &format!(" {} an approved review removes them", g.dot);
        }
        r.push(("", says));
    }
    let room = w.saturating_sub(LABEL_W).max(4);
    let mut out = vec![];
    for (k, v) in r.into_iter().filter(|(_, v)| !v.is_empty()) {
        for (i, l) in wrap(&v, room).into_iter().enumerate() {
            out.push((if i == 0 { k.to_string() } else { String::new() }, l));
        }
    }
    out
}

fn help_rows(g: &Glyphs) -> Vec<(String, String)> {
    let kv = |k: &str, v: &str| (k.to_string(), v.to_string());
    vec![
        kv("esc q", "close"),
        kv(&format!("{} j k", g.key_updown), "scroll"),
        kv("PgUp PgDn", "a page"),
        kv("? F1", "this help"),
    ]
}

fn bottom(x: &Facts, g: &Glyphs, at: chrome::Areas) -> usize {
    rows(x, g, at.cols(), false).len().saturating_sub(at.rows())
}

fn label(s: &Screen) -> Option<&Label> {
    s.facts.as_ref().ok()?.label.as_ref()
}

pub fn render(f: &mut Frame, area: Rect, th: &Theme, s: &Screen) -> chrome::Drawn {
    if let Some(card) = chrome::small(f, area, th, (MIN_W, MIN_H)) {
        return card;
    }
    if let (Some(top), Ok(_)) = (s.help, &s.facts) {
        return chrome::help(f, area, th, &help_rows(&th.g), top).2;
    }
    // the pane by its name and place, never its id (#1407)
    let at = chrome::room(area);
    let pane = label(s).map_or_else(String::new, |l| l.short(&th.g));
    let of = format!("for {pane}");
    let title = Some(("Info", chrome::Fact::Name(if pane.is_empty() { "" } else { &of })));
    let kv = |k: &str, v: &str| (k.to_string(), v.to_string());
    let mut hints = vec![kv("esc", "close")];
    let (mut count, mut lines) = (String::new(), vec![]);
    match &s.facts {
        Err(e) => lines.extend(wrap(e, at.cols()).into_iter().map(|l| Line::styled(l, Style::new().fg(th.needs)))),
        Ok(x) => {
            hints.insert(0, kv("?", "keys"));
            let all = rows(x, &th.g, at.cols(), false);
            let top = s.top.min(all.len().saturating_sub(at.rows()));
            let last = (top + at.rows()).min(all.len());
            if all.len() > at.rows() {
                hints.insert(0, kv(th.g.key_updown, "scroll"));
                count = format!("{}-{last} of {}", top + 1, all.len());
            }
            lines.extend(all[top..last].iter().map(|(k, v)| {
                let pad = " ".repeat(LABEL_W.saturating_sub(k.width()));
                let mark = state_of(x).filter(|_| k == STATE).map(|s| {
                    let now = crate::data::sessions::now();
                    th.sign(s, x.quiet, x.began.map(|t| now.saturating_sub(t)))
                });
                let (mark, colour) = mark.unwrap_or(("", th.value));
                let v = if mark.is_empty() { v } else { &v[1..] };
                Line::from(vec![
                    Span::styled(format!("{k}{pad}"), Style::new().fg(th.label)),
                    Span::styled(mark, Style::new().fg(colour)),
                    Span::styled(v.to_string(), Style::new().fg(th.value)),
                ])
            }));
        }
    }
    let shell = chrome::Shell { title, hints, count };
    let drawn = shell.draw(f, area, th);
    f.render_widget(Paragraph::new(lines), at.body);
    drawn
}

/// A key over `area`. The help takes any key but a scroll key as its close.
pub fn key(s: &mut Screen, th: &Theme, code: KeyCode, area: Rect) -> Out {
    if let Some(t) = s.help {
        s.help = chrome::help_scroll(code, t, &help_rows(&th.g), area);
        return Out::Stay;
    }
    if matches!(code, KeyCode::Esc | KeyCode::Char('q')) || chrome::too_small(area, (MIN_W, MIN_H)) {
        return Out::Close;
    }
    let Ok(x) = &s.facts else { return Out::Stay };
    match code {
        KeyCode::Char('?') | KeyCode::F(1) => s.help = Some(0),
        c => {
            let at = chrome::room(area);
            let b = bottom(x, &th.g, at);
            if let Some(t) = chrome::scroll(c, s.top, b, at.rows()) {
                s.top = t;
            }
        }
    }
    Out::Stay
}

/// The rows as the shell printed them: a label padded to ten, a space, the
/// value, nothing wrapped. `cockpit-tui info --text %N` prints these, for a
/// script and for the suite's field checks.
pub fn text(x: &Facts) -> String {
    rows(x, &Glyphs::unicode(), 100_000, true)
        .iter()
        // the shell's continuation line is eleven spaces, not ten
        .map(|(k, v)| {
            if k.is_empty() {
                format!("{:11}{v}\n", "")
            } else {
                format!("{k:<9} {v}\n")
            }
        })
        .collect()
}

/// `cockpit-tui info [--text|--json] %N`: the screen alone, until esc or q. Exit 2
/// for a bad pane id, 1 for no terminal or no such pane. `--json` is for scripts:
/// `{"dir": ..., "source": ...}`, the work dir the board's stat uses (#452), as lossy
/// UTF-8, and its source as `workdir --source` names it (#1355).
pub fn main(args: &[String]) -> i32 {
    let (flag, args) = match args.split_first() {
        Some((f, rest)) if f == "--text" || f == "--json" => (f.as_str(), rest),
        _ => ("", args),
    };
    let Some(pane) = args.first().filter(|p| args.len() == 1 && crate::board::is_pane_id(p)) else {
        crate::out::err_line("cockpit-tui: info needs one pane id like %3, after an optional --text or --json");
        return 2;
    };
    if !flag.is_empty() {
        return match gather(pane) {
            Ok(x) if flag == "--json" => {
                crate::out::line(serde_json::json!({"dir": x.work, "source": x.source.as_str()}));
                0
            }
            Ok(x) => {
                crate::out::print(text(&x));
                0
            }
            Err(e) => {
                crate::out::err_line(format_args!("cockpit-tui: {e}"));
                1
            }
        };
    }
    if crate::backend::open_input(|| crate::backend::restore(crate::backend::Screen::Stdout, false)).is_err() {
        crate::out::err_line("cockpit-tui: info: no usable terminal");
        return 1;
    }
    let th = Theme::load();
    let mut s = Screen::open(pane);
    let mut term = match crate::backend::init(false, true) {
        Ok(t) => t,
        Err(e) => {
            crate::out::err_line(format_args!("cockpit-tui: info: {e}"));
            return 1;
        }
    };
    let mut taps = chrome::Taps::default();
    let code = loop {
        let _ = taps.draw(&mut term, |f| render(f, f.area(), &th, &s));
        match taps.next(None) {
            Ok(Some(chrome::Input::Key(k))) => {
                let sz = term.size().unwrap_or_default();
                if let Out::Close = key(&mut s, &th, k.code, Rect::new(0, 0, sz.width, sz.height)) {
                    break 0;
                }
            }
            Ok(_) => {}
            Err(_) => break 1,
        }
    };
    drop(term);
    crate::backend::restore(crate::backend::Screen::Stdout, false);
    code
}
