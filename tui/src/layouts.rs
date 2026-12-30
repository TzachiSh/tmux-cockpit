//! `cockpit-tui layouts`: the layout saves picker (#1691 task 5). Rows are saves, newest first;
//! the screen is pick.rs's, with no filter, since its letters are commands. The preview is what
//! Enter would do: the restore's plan on the live server, and the last restore's report when it was
//! of that save. Like the sessions picker it prints one action line and the caller
//! (`scripts/tm`) acts: `restore <save>`. `s` saves the layout now, in-process.
use crate::chrome::{self, Input, Taps};
use crate::data::plural;
use crate::layout::{self, Listed, Report};
use crate::panel::view::wrap;
use crate::pick::{self, Look, Pick};
use crate::sessions::{Act, emit};
use crate::theme::{Glyphs, Theme};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use std::collections::HashSet;
use std::ops::Range;
use std::sync::mpsc;
use std::time::Duration;
use unicode_width::UnicodeWidthStr;

const USAGE: &str = "cockpit-tui layouts [--resurrect continuum|resurrect]";
/// Before each continued part of a wrapped preview line.
const INDENT: &str = "  ";

/// `--resurrect`: what `scripts/lib/resurrect.sh`'s `resurrect_state` found on the server, which
/// the launcher passes on. The rule stays there; the screen only says it.
pub struct Args {
    pub resurrect: Option<String>,
}

pub fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut a = Args { resurrect: None };
    let mut it = args.iter();
    while let Some(x) = it.next() {
        match x.as_str() {
            "--resurrect" => {
                let v = it.next().ok_or("--resurrect needs continuum or resurrect")?;
                if v != "continuum" && v != "resurrect" {
                    return Err(format!("--resurrect wants continuum or resurrect, not {v}"));
                }
                a.resurrect = Some(v.clone());
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(a)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Continue,
    /// `restore <save>`
    Act(Act),
    /// `s`: the caller saves, then [`View::reload`]s.
    Save,
    Cancel,
}

pub struct View {
    pub pick: Pick,
    pub saves: Vec<Listed>,
    now: u64,
    /// Each save's plan once read: `layout plan`'s lines, or why there is none.
    plans: Vec<(String, Result<String, String>)>,
    /// The plan asked for last and not answered yet.
    pending: Option<String>,
    /// The saves `s` asked for that are not done yet.
    saving: usize,
    report: Option<Report>,
    warn: Option<String>,
    pub note: Option<String>,
    g: Glyphs,
}

fn rows(v: &[Listed]) -> Vec<pick::Row> {
    v.iter()
        .map(|s| pick::Row {
            key: s.name.clone().into_bytes(),
            text: s.name.clone(),
        })
        .collect()
}

/// What [`change`] says of two saves with as many panes, windows and sessions.
const SAME: &str = "same size";

/// How save `new` differs from the save before it, `old`: its panes, else its windows, else its
/// sessions, or `same size`. Nothing when either cannot be read, or there is none before it.
pub fn change(new: &Result<[usize; 5], String>, old: Option<&Result<[usize; 5], String>>) -> String {
    let (Ok(n), Some(Ok(o))) = (new, old) else { return String::new() };
    for (i, one) in [(2, "pane"), (1, "window"), (0, "session")] {
        let (a, b) = (n[i], o[i]);
        if a != b {
            let word = if a < b { "fewer" } else { "more" };
            return format!("{} {word}", plural(a.abs_diff(b), one));
        }
    }
    SAME.into()
}

impl View {
    pub fn new(saves: Vec<Listed>, now: u64, a: &Args, g: Glyphs) -> Self {
        let mut pick = Pick::new(
            rows(&saves),
            &pick::Opts {
                title: "Layout saves".into(),
                fact: String::new(),
                header: String::new(),
                preview: None,
                copy: false,
            },
            Some(String::new()),
        );
        pick.filter = false;
        pick.list_pct = 50;
        // The short form of the advice the doctor and tm give, scripts/lib/resurrect.sh's
        // RESURRECT_FIX: drop both plugins from tmux.conf (#1691). The header is one row, and
        // each line fits it whole at 80 columns.
        let warn = a.resurrect.as_deref().map(|r| {
            let (w, d) = (g.warn, g.dot);
            match r {
                "continuum" => format!("{w} continuum restores first {d} drop it and tmux-resurrect from tmux.conf"),
                _ => format!("{w} tmux-resurrect is loaded {d} drop it and tmux-continuum from tmux.conf"),
            }
        });
        Self {
            pick,
            saves,
            now,
            plans: Vec::new(),
            pending: None,
            saving: 0,
            report: None,
            warn,
            note: None,
            g,
        }
    }

    /// The saves again, after `s`: the save named `select` is selected, else the row that was.
    pub fn reload(&mut self, saves: Vec<Listed>, now: u64, area: Rect, select: Option<&str>) {
        self.saves = saves;
        self.now = now;
        self.pick.set_rows(rows(&self.saves), area);
        if let Some(name) = select
            && let Some(i) = self.pick.shown.iter().position(|&r| self.pick.rows[r].key == name.as_bytes())
        {
            self.pick.sel = i;
        }
        self.pick.clamp(area);
    }

    pub fn selected(&self) -> Option<&Listed> {
        let &i = self.pick.shown.get(self.pick.sel)?;
        self.saves.iter().find(|s| s.name.as_bytes() == self.pick.rows[i].key)
    }

    /// The selected save, once, when its plan is neither read nor being read: the caller reads
    /// it off the key thread and hands it to [`View::set_plan`]. Only the newest asked is
    /// pending, so the reader may skip the ones a person scrolled past.
    pub fn plan_request(&mut self) -> Option<String> {
        let s = self.selected()?;
        let read = self.plans.iter().any(|(n, _)| *n == s.name);
        if s.counts.is_err() || read || self.pending.as_deref() == Some(s.name.as_str()) {
            return None;
        }
        self.pending = Some(s.name.clone());
        self.pending.clone()
    }

    pub fn set_plan(&mut self, name: &str, plan: Result<String, String>) {
        if self.pending.as_deref() == Some(name) {
            self.pending = None;
        }
        self.plans.retain(|(n, _)| n != name);
        self.plans.push((name.to_string(), plan));
    }

    /// A save `s` asked for is done: `layout save`'s line goes in the header, and the save it
    /// names is selected.
    fn saved(&mut self, said: Result<String, String>, listed: Result<(Vec<Listed>, u64), String>, area: Rect) {
        self.saving = self.saving.saturating_sub(1);
        let named = said.as_ref().ok().and_then(|l| saved_name(l));
        self.note = Some(match &said {
            Ok(line) => line.trim_end().to_string(),
            Err(why) => format!("{} {why}", self.g.error),
        });
        match listed {
            Ok((saves, now)) => self.reload(saves, now, area, named.as_deref()),
            Err(why) => self.note = Some(format!("{} {why}", self.g.error)),
        }
    }

    pub fn set_report(&mut self, r: Option<Report>) {
        self.report = r;
    }

    fn before(&self, name: &str) -> Option<&Listed> {
        let i = self.saves.iter().position(|s| s.name == name)?;
        self.saves.get(i + 1)
    }

    fn restore(s: &Listed) -> Step {
        Step::Act(Act {
            line: format!("restore {}", s.name),
            text: None,
            expect: None,
        })
    }

    pub fn key(&mut self, k: KeyEvent, area: Rect) -> Step {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && k.code == KeyCode::Char('c') {
            return Step::Cancel;
        }
        if pick::too_small(area) || self.pick.help.is_some() {
            return match self.pick.key(k, area) {
                pick::Outcome::Cancel => Step::Cancel,
                _ => Step::Continue,
            };
        }
        // `saving…` stays while a save is queued: leaving waits for it, and the screen says why.
        if self.saving == 0 {
            self.note = None;
        }
        let plain = k.modifiers.difference(KeyModifiers::SHIFT).is_empty();
        let k = match k.code {
            KeyCode::Enter => return self.selected().map_or(Step::Continue, Self::restore),
            KeyCode::Char('s') if plain => {
                self.saving += 1;
                self.note = Some("saving…".into());
                return Step::Save;
            }
            KeyCode::Char('q') if plain => return Step::Cancel,
            KeyCode::Char('j') if plain => KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
            KeyCode::Char('k') if plain => KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
            _ => k,
        };
        match self.pick.key(k, area) {
            pick::Outcome::Cancel => Step::Cancel,
            _ => Step::Continue,
        }
    }

    /// A tap on a row ([`Pick::tap`]).
    pub fn tap(&mut self, row: usize) -> Step {
        match self.pick.tap(row) {
            true => self.selected().map_or(Step::Continue, Self::restore),
            false => Step::Continue,
        }
    }

    /// The line over the list: a note, else the warning, else the count.
    pub fn header(&self) -> String {
        self.note
            .clone()
            .or_else(|| self.warn.clone())
            .unwrap_or_else(|| plural(self.saves.len(), "save"))
    }

    /// What Enter would do: the save, what it holds and how it differs from the one before, its
    /// restore's plan, and the last restore's report when it was of this save. Each line is
    /// wrapped to `width`, so a failed pane's reason is never cut.
    /// With it, the rows that say why the plan failed.
    pub fn preview(&self, th: &Theme, width: usize) -> (String, Range<usize>) {
        let Some(s) = self.selected() else { return Default::default() };
        let mut failed = 0..0;
        let age = layout::age(self.now.saturating_sub(s.ms) / 1000);
        let mut out = format!("{} {} {age} ago\n", s.why[1], th.g.dot);
        out.push_str(&match &s.counts {
            Ok(n) => layout::summary_of(n),
            Err(why) => format!("cannot be read: {why}"),
        });
        out.push('\n');
        let ch = change(&s.counts, self.before(&s.name).map(|b| &b.counts));
        if !ch.is_empty() {
            let than = if ch == SAME { "as" } else { "than" };
            out.push_str(&format!("{ch} {than} the save before\n"));
        }
        // `tm -r` takes it, and a long plan would push it out of sight
        out.push_str(&format!("{}\n", s.name));
        if s.counts.is_ok() {
            out.push('\n');
            match self.plans.iter().find(|(n, _)| *n == s.name).map(|(_, p)| p) {
                None => out.push_str("reading what a restore would do…\n"),
                Some(Ok(plan)) => out.push_str(plan),
                Some(Err(why)) => {
                    let from = out.lines().count();
                    out.push_str(&format!("{} {why}\n", th.g.error));
                    failed = from..out.lines().count();
                }
            }
        }
        if let Some(r) = self.report.as_ref().filter(|r| r.save == s.name) {
            let age = layout::age(self.now.saturating_sub(r.ms) / 1000);
            out.push_str(&format!("\n{d}{d} last restore, {age} ago {d}{d}\n{}", r.body, d = th.g.ndash));
        }
        // pick draws a preview line in its width less the border and a column of pad; every part
        // is wrapped short of that by the continuation's indent, so none is cut
        let w = width.saturating_sub(2 + INDENT.len()).max(20);
        let (mut lines, mut red) = (Vec::new(), 0..0);
        for (i, l) in out.trim_end().lines().enumerate() {
            if i == failed.start {
                red.start = lines.len();
            }
            let mut parts = wrap(l, w).into_iter();
            lines.extend(parts.next());
            lines.extend(parts.map(|p| format!("{INDENT}{p}")));
            if failed.contains(&i) {
                red.end = lines.len();
            }
        }
        (lines.join("\n"), red)
    }

    fn hints(&self) -> Vec<(String, String)> {
        let h = |k: &str, v: &str| (k.to_string(), v.to_string());
        let mut v = Vec::new();
        if !self.saves.is_empty() {
            v.push(h("Enter", "restore"));
        }
        v.extend([h("s", "save now"), h(self.g.key_updown, "move"), h("?", "keys"), h("esc", "close")]);
        v
    }

    pub fn help(&self) -> Vec<(String, String)> {
        let r = |k: &str, v: &str| (k.to_string(), v.to_string());
        let g = &self.g;
        let mut rows = vec![
            r("", "move"),
            r(&format!("{}  j k  ^N ^P", g.key_updown), "one row"),
            r("PgUp PgDn", "one page"),
            r("Home End", "the newest save, the oldest"),
            r("click", "choose a save; a second click restores it"),
            r("wheel", "scroll"),
            r("", "act"),
            r("Enter", "restore the save, then open its first session"),
            r("s", "save the layout now"),
            r("", "leave"),
            r("esc  q  ^C", "close"),
            r("?  F1", "this help"),
            r("", "why there is a save"),
        ];
        rows.extend(layout::whys().map(|[word, full]| r(word, full)));
        rows
    }

    fn line(&self, i: usize, sel: bool, w: usize, th: &Theme) -> Line<'static> {
        let s = &self.saves[i];
        let meta = Style::new().fg(th.meta);
        let age = layout::age(self.now.saturating_sub(s.ms) / 1000);
        let lead = format!("{age:>3} {:<7}", s.why[0]);
        let (what, ch) = match &s.counts {
            Ok(n) => (plural(n[2], "pane"), change(&s.counts, self.saves.get(i + 1).map(|b| &b.counts))),
            Err(_) => ("cannot be read".to_string(), String::new()),
        };
        let room = w.saturating_sub(lead.width() + 1);
        let what = th.g.trunc(&what, room.max(1));
        let ch = th.g.trunc(&ch, room.saturating_sub(what.width() + 2));
        let pad = room.saturating_sub(what.width() + ch.width());
        Line::from(vec![
            Span::styled(lead, meta),
            Span::raw(" "),
            Span::styled(what, chrome::name(th, sel)),
            Span::raw(" ".repeat(pad)),
            Span::styled(ch, meta),
        ])
    }
}

/// Syncs what depends on the selection, then draws.
pub fn draw(f: &mut Frame, area: Rect, v: &mut View, th: &Theme) -> chrome::Drawn {
    v.pick.header = v.header();
    v.pick.keys = v.help();
    let pw = pick::geo(area, &v.pick).preview.map_or(0, |r| r.width as usize);
    let (text, failed) = v.preview(th, pw);
    (v.pick.preview, v.pick.failed) = (Some(text), failed);
    let row = |i: usize, sel: bool, w: usize| v.line(i, sel, w, th);
    let look = Look {
        hints: Some(v.hints()),
        row: Some(&row),
        empty: Some("No saves yet. Press s to save the layout now.".into()),
        note: v.note.is_some() || v.warn.is_some(),
        ..Default::default()
    };
    pick::render_with(f, area, &v.pick, th, &look)
}

/// Exit 0 with an action written, 1 for a cancel (nothing written), 2 for a bad argument, no
/// terminal or saves that cannot be listed, 3 when the action could not be written.
pub fn main(args: &[String]) -> i32 {
    let a = match parse_args(args) {
        Ok(a) => a,
        Err(e) => {
            crate::out::err_line(format_args!("cockpit-tui: layouts: {e}\n{USAGE}"));
            return 2;
        }
    };
    let file = std::env::var("COCKPIT_ACTION").ok().filter(|f| !f.is_empty());
    let (saves, now) = match layout::listed() {
        Ok(l) => l,
        Err(why) => {
            crate::out::err_line(format_args!("cockpit-tui: layouts: {why}"));
            return 2;
        }
    };
    let th = Theme::load();
    let mut v = View::new(saves, now, &a, th.g);
    match layout::last_report() {
        Ok(r) => v.set_report(r),
        Err(why) => v.note = Some(format!("{} the last report: {why}", th.g.error)),
    }
    let mut term = match pick::open_screen("layouts") {
        Ok(t) => t,
        Err(c) => return c,
    };
    // A plan forks tmux and waits on the saves' lock, and so does a save. One thread does both,
    // in turn, off the key thread: a save waits for the plan being read, never for a lock the
    // screen holds.
    let (jobs, queued) = mpsc::channel::<Job>();
    let (tx, rx) = mpsc::channel::<Done>();
    std::thread::spawn(move || work(queued, tx, layout::plan_text, || Done::Saved(layout::save_now(), layout::listed())));
    let mut taps = Taps::default();
    let mut dirty = true;
    let step = loop {
        let area = pick::screen(&term);
        for done in rx.try_iter() {
            dirty = true;
            match done {
                Done::Plan(name, plan) => v.set_plan(&name, plan),
                Done::Saved(said, listed) => v.saved(said, listed, area),
            }
        }
        v.pick.clamp(area);
        if let Some(name) = v.plan_request() {
            let _ = jobs.send(Job::Plan(name));
        }
        // after what came, so a tap is on the rows that are there
        if dirty && taps.draw(&mut term, |f| draw(f, f.area(), &mut v, &th)).is_err() {
            break Step::Cancel;
        }
        dirty = false;
        let came = match taps.next(Some(Duration::from_millis(100))) {
            Ok(None) => continue,
            Ok(Some(came)) => came,
            Err(_) => break Step::Cancel,
        };
        dirty = true;
        let s = match came {
            Input::Key(k) => v.key(k, area),
            Input::Row(i) => v.tap(i),
            Input::Mouse(m) => {
                v.pick.wheel(m, area);
                Step::Continue
            }
            Input::Nothing | Input::Answer(_) => Step::Continue,
        };
        match s {
            Step::Continue => {}
            Step::Save => {
                let _ = jobs.send(Job::Save);
            }
            s => break s,
        }
    };
    wait_for_saves(&mut v, &rx, pick::screen(&term));
    drop(jobs);
    drop(term);
    crate::backend::restore(crate::backend::Screen::Tty, false);
    match step {
        Step::Act(act) => match emit(&act, file.as_deref()) {
            Ok(()) => 0,
            Err(e) => {
                crate::out::err_line(format_args!("cockpit-tui: layouts: cannot write the action: {e}"));
                3
            }
        },
        _ => 1,
    }
}

/// What the layout thread does: read a save's plan, or save now.
#[derive(Debug, PartialEq)]
enum Job {
    Plan(String),
    Save,
}

/// What it did.
enum Done {
    Plan(String, Result<String, String>),
    /// `layout save`'s line, and the saves after it.
    Saved(Result<String, String>, Result<(Vec<Listed>, u64), String>),
}

/// Of the jobs waiting, those worth doing, in order: every save, and only the newest plan asked
/// for, so scrolling past a row reads no plan for it. A plan in `read` is not read again: a
/// person back on a row whose plan was being read asks again, and the first answer is the
/// answer. The plan kept goes in `read`.
fn worth_doing(mut jobs: Vec<Job>, read: &mut HashSet<String>) -> Vec<Job> {
    let newest = jobs.iter().rposition(|j| matches!(j, Job::Plan(_)));
    let mut i = 0;
    jobs.retain(|j| {
        let keep = match j {
            Job::Plan(name) => Some(i) == newest && read.insert(name.clone()),
            Job::Save => true,
        };
        i += 1;
        keep
    });
    jobs
}

/// The layout thread: reads the plans and makes the saves the screen asks for, in turn, until the
/// screen drops its end. `plan` reads a save's plan, and `save` saves and lists the saves after.
fn work(queued: mpsc::Receiver<Job>, tx: mpsc::Sender<Done>, plan: impl Fn(&str) -> Result<String, String>, save: impl Fn() -> Done) {
    let mut read = HashSet::new();
    while let Ok(first) = queued.recv() {
        let waiting: Vec<Job> = std::iter::once(first).chain(queued.try_iter()).collect();
        for job in worth_doing(waiting, &mut read) {
            let done = match job {
                Job::Plan(name) => {
                    let p = plan(&name);
                    Done::Plan(name, p)
                }
                Job::Save => save(),
            };
            if tx.send(done).is_err() {
                return;
            }
        }
    }
}

/// Waits for each save `s` asked for that is not done: the process exits once the screen goes,
/// and that would end the layout thread with a save still queued, or half written.
fn wait_for_saves(v: &mut View, rx: &mpsc::Receiver<Done>, area: Rect) {
    while v.saving > 0 {
        match rx.recv() {
            Ok(Done::Saved(said, listed)) => v.saved(said, listed, area),
            Ok(Done::Plan(name, plan)) => v.set_plan(&name, plan),
            Err(_) => break,
        }
    }
}

/// The save `layout save`'s line names: `saved <name>: …`, or `same as <name>`, which a note can
/// follow (`; left out …`). A save's name is digits, letters, `-` and `.`.
fn saved_name(line: &str) -> Option<String> {
    let rest = line.strip_prefix("saved ").or_else(|| line.strip_prefix("same as "))?;
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '.'))
        .unwrap_or(rest.len());
    Some(rest[..end].to_string())
}
