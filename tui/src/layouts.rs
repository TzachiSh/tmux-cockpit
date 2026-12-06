//! `cockpit-tui layouts`: the layout saves picker (#1691 task 5). Rows are saves, newest first;
//! the screen is pick.rs's, with no filter, since its letters are commands. The preview is what
//! ↵ would do: the restore's plan on the live server, and the last restore's report when it was
//! of that save. Like the sessions picker it prints one action line and the caller
//! (`scripts/tm`) acts: `restore <save>`. `s` saves the layout now, in-process.
use crate::data::plural;
use crate::layout::{self, Listed, Report};
use crate::panel::view::wrap;
use crate::pick::{self, Look, Pick};
use crate::sessions::{Act, emit};
use crate::theme::{Glyphs, Theme};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use std::collections::HashSet;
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
    "same size".into()
}

impl View {
    pub fn new(saves: Vec<Listed>, now: u64, a: &Args, g: Glyphs) -> Self {
        let mut pick = Pick::new(
            rows(&saves),
            &pick::Opts {
                prompt: "layout saves".into(),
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

    /// A click selects; a click on the row already selected restores it, so a stray tap never
    /// does.
    pub fn mouse(&mut self, m: MouseEvent, area: Rect) -> Step {
        if pick::too_small(area) || self.pick.help.is_some() {
            return Step::Continue;
        }
        // the header's row decides where the list starts
        self.pick.header = self.header();
        let hit = self.pick.click_chooses(m, area);
        match self.selected() {
            Some(s) if hit => Self::restore(s),
            _ => Step::Continue,
        }
    }

    /// The line under the prompt: a note, else the warning, else the count.
    pub fn header(&self) -> String {
        self.note
            .clone()
            .or_else(|| self.warn.clone())
            .unwrap_or_else(|| plural(self.saves.len(), "save"))
    }

    /// What ↵ would do: the save, what it holds and how it differs from the one before, its
    /// restore's plan, and the last restore's report when it was of this save. Each line is
    /// wrapped to `width`, so a failed pane's reason is never cut.
    pub fn preview(&self, th: &Theme, width: usize) -> String {
        let Some(s) = self.selected() else { return String::new() };
        let age = layout::age(self.now.saturating_sub(s.ms) / 1000);
        let mut out = format!("{} {} {age} ago\n", s.name, th.g.dot);
        out.push_str(&match &s.counts {
            Ok(n) => layout::summary_of(n),
            Err(why) => format!("cannot be read: {why}"),
        });
        out.push('\n');
        let ch = change(&s.counts, self.before(&s.name).map(|b| &b.counts));
        if !ch.is_empty() {
            out.push_str(&format!("{ch} than the save before\n"));
        }
        if s.counts.is_ok() {
            out.push('\n');
            match self.plans.iter().find(|(n, _)| *n == s.name).map(|(_, p)| p) {
                None => out.push_str("reading what a restore would do…\n"),
                Some(Ok(plan)) => out.push_str(plan),
                Some(Err(why)) => out.push_str(&format!("{} {why}\n", th.g.error)),
            }
        }
        if let Some(r) = self.report.as_ref().filter(|r| r.save == s.name) {
            let age = layout::age(self.now.saturating_sub(r.ms) / 1000);
            out.push_str(&format!("\n{d}{d} last restore, {age} ago {d}{d}\n{}", r.body, d = th.g.ndash));
        }
        // pick draws a preview line in its width less the border and a column of pad; every part
        // is wrapped short of that by the continuation's indent, so none is cut
        let w = width.saturating_sub(2 + INDENT.len()).max(20);
        let mut lines = Vec::new();
        for l in out.trim_end().lines() {
            let mut parts = wrap(l, w).into_iter();
            lines.extend(parts.next());
            lines.extend(parts.map(|p| format!("{INDENT}{p}")));
        }
        lines.join("\n")
    }

    fn hints(&self) -> Vec<(String, String)> {
        let h = |k: &str, v: &str| (k.to_string(), v.to_string());
        let mut v = Vec::new();
        if !self.saves.is_empty() {
            v.push(h(self.g.key_enter, "restore"));
        }
        v.extend([h("s", "save now"), h("F1", "keys"), h("esc", "cancel")]);
        v
    }

    pub fn help(&self) -> Vec<(String, String)> {
        let r = |k: &str, v: &str| (k.to_string(), v.to_string());
        let g = &self.g;
        vec![
            r("", "move"),
            r(&format!("{}  j k  ^N ^P", g.key_updown), "one row"),
            r("PgUp PgDn", "one page"),
            r("Home End", "the newest / the oldest save"),
            r("click  wheel", "select a row, click it again to restore it / scroll"),
            r("", "act"),
            r(g.key_enter, "restore the save, then go to its first session"),
            r("s", "save the layout now"),
            r("", "leave"),
            r("esc  q  ^C", "cancel, print nothing"),
            r("F1", "this help"),
        ]
    }

    fn line(&self, r: &pick::Row, sel: bool, w: usize, th: &Theme) -> Line<'static> {
        let Some(i) = self.saves.iter().position(|s| s.name.as_bytes() == r.key) else {
            return Line::default();
        };
        let s = &self.saves[i];
        let (value, meta, accent) = (Style::new().fg(th.value), Style::new().fg(th.meta), Style::new().fg(th.accent));
        let age = layout::age(self.now.saturating_sub(s.ms) / 1000);
        let lead = format!(" {age:>3} {:<7}", s.trigger);
        let (what, ch) = match &s.counts {
            Ok(n) => (plural(n[2], "pane"), change(&s.counts, self.saves.get(i + 1).map(|b| &b.counts))),
            Err(_) => ("cannot be read".to_string(), String::new()),
        };
        let room = w.saturating_sub(1 + lead.width() + 1);
        let what = th.g.trunc(&what, room.max(1));
        let ch = th.g.trunc(&ch, room.saturating_sub(what.width() + 2));
        let pad = room.saturating_sub(what.width() + ch.width());
        let what_style = if sel { value.add_modifier(Modifier::BOLD) } else { value };
        Line::from(vec![
            if sel { Span::styled(th.g.active, accent) } else { Span::raw(" ") },
            Span::styled(lead, meta),
            Span::raw(" "),
            Span::styled(what, what_style),
            Span::raw(" ".repeat(pad)),
            Span::styled(ch, meta),
        ])
    }
}

/// Syncs what depends on the selection, then draws.
pub fn draw(f: &mut Frame, area: Rect, v: &mut View, th: &Theme) {
    v.pick.header = v.header();
    let pw = pick::geo(area, &v.pick).preview.map_or(0, |r| r.width as usize);
    v.pick.preview = Some(v.preview(th, pw));
    let row = |r: &pick::Row, sel: bool, w: usize| v.line(r, sel, w, th);
    let look = Look {
        title: Some("layouts"),
        hints: Some(v.hints()),
        help: Some(v.help()),
        row: Some(&row),
        empty: Some(format!("no saves yet {} s saves the layout now", th.g.dot)),
    };
    pick::render_with(f, area, &v.pick, th, &look);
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
    let mut dirty = true;
    let step = loop {
        let area = pick::screen(&term);
        v.pick.clamp(area);
        if let Some(name) = v.plan_request() {
            let _ = jobs.send(Job::Plan(name));
        }
        if dirty && term.draw(|f| draw(f, f.area(), &mut v, &th)).is_err() {
            break Step::Cancel;
        }
        dirty = false;
        for done in rx.try_iter() {
            dirty = true;
            match done {
                Done::Plan(name, plan) => v.set_plan(&name, plan),
                Done::Saved(said, listed) => v.saved(said, listed, area),
            }
        }
        match event::poll(Duration::from_millis(100)) {
            Ok(false) => continue,
            Err(_) => break Step::Cancel,
            Ok(true) => {}
        }
        dirty = true;
        let s = match event::read() {
            Ok(Event::Key(k)) if k.kind != KeyEventKind::Release => v.key(k, area),
            Ok(Event::Mouse(m)) => v.mouse(m, area),
            Ok(_) => Step::Continue,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => Step::Continue,
            Err(_) => Step::Cancel,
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

#[cfg(test)]
mod tests {
    use super::{Args, Done, Job, Step, View, saved_name, wait_for_saves, work, worth_doing};
    use crate::theme::Glyphs;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::layout::Rect;
    use std::collections::HashSet;
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::Duration;

    /// Every save is made, and of the plans waiting only the newest is read.
    #[test]
    fn of_the_jobs_waiting_every_save_and_the_newest_plan() {
        let p = |n: &str| Job::Plan(n.into());
        let mut read = HashSet::new();
        assert_eq!(
            worth_doing(vec![p("a"), p("b"), Job::Save, p("c")], &mut read),
            vec![Job::Save, p("c")]
        );
        assert_eq!(
            worth_doing(vec![p("a"), Job::Save, Job::Save], &mut read),
            vec![p("a"), Job::Save, Job::Save]
        );
        assert_eq!(worth_doing(vec![Job::Save], &mut read), vec![Job::Save]);
        assert_eq!(worth_doing(vec![], &mut read), vec![]);
    }

    /// A plan read once is not read again: a person who scrolls back to a row while its plan is
    /// read asks for it a second time, and the answer to the first ask is the answer.
    #[test]
    fn a_plan_read_once_is_not_read_again() {
        let p = |n: &str| Job::Plan(n.into());
        let mut read = HashSet::new();
        assert_eq!(worth_doing(vec![p("a")], &mut read), vec![p("a")]);
        assert_eq!(worth_doing(vec![p("b"), p("a")], &mut read), vec![]);
        assert_eq!(worth_doing(vec![p("a"), Job::Save], &mut read), vec![Job::Save]);
        assert_eq!(worth_doing(vec![p("b")], &mut read), vec![p("b")]);
    }

    /// The layout thread reads a save's plan once, across what it was asked in turn, and makes
    /// every save, after the plan asked for before it.
    #[test]
    fn the_layout_thread_reads_a_plan_once_and_makes_every_save() {
        let (jobs, queued) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&asked);
        let t = std::thread::spawn(move || {
            work(
                queued,
                tx,
                move |n: &str| {
                    log.lock().unwrap().push(n.to_string());
                    Ok(format!("plan of {n}"))
                },
                || Done::Saved(Ok("saved x".into()), Ok((Vec::new(), 0))),
            )
        });
        // A bound on each wait: a thread that drops a job fails the test, not hangs it.
        let answer = || rx.recv_timeout(Duration::from_secs(10));
        jobs.send(Job::Plan("a".into())).unwrap();
        assert!(matches!(answer(), Ok(Done::Plan(n, Ok(p))) if n == "a" && p == "plan of a"));
        jobs.send(Job::Plan("a".into())).unwrap();
        jobs.send(Job::Save).unwrap();
        assert!(matches!(answer(), Ok(Done::Saved(..))), "the save is made");
        drop(jobs);
        t.join().unwrap();
        assert!(rx.try_recv().is_err(), "nothing more: a's plan is not read again");
        assert_eq!(*asked.lock().unwrap(), vec!["a".to_string()]);
    }

    /// `saving…` stays in the header while a save is queued, whatever keys come, so the screen
    /// that waits for it on leaving still says so. The save's own line replaces it, and goes with
    /// the next key.
    #[test]
    fn the_saving_note_stays_until_the_save_is_done() {
        let area = Rect::new(0, 0, 80, 14);
        let mut v = View::new(Vec::new(), 0, &Args { resurrect: None }, Glyphs::unicode());
        let key = |c| KeyEvent::new(c, KeyModifiers::NONE);
        assert!(matches!(v.key(key(KeyCode::Char('s')), area), Step::Save));
        v.key(key(KeyCode::Down), area);
        assert_eq!(v.note.as_deref(), Some("saving…"));
        v.saved(Ok("saved 1795964400000-manual.json: 1 session\n".into()), Ok((Vec::new(), 0)), area);
        assert_eq!(v.note.as_deref(), Some("saved 1795964400000-manual.json: 1 session"));
        v.key(key(KeyCode::Down), area);
        assert_eq!(v.note, None);
    }

    /// The screen waits for each save `s` asked for before it goes, as the process exits next and
    /// would end the layout thread with a save still queued, or half written. It waits for those
    /// alone.
    #[test]
    fn leaving_waits_for_every_save_asked_for() {
        let area = Rect::new(0, 0, 80, 14);
        let mut v = View::new(Vec::new(), 0, &Args { resurrect: None }, Glyphs::unicode());
        let s = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE);
        assert!(matches!(v.key(s, area), Step::Save));
        assert!(matches!(v.key(s, area), Step::Save));
        let (tx, rx) = mpsc::channel();
        let saved = || Done::Saved(Ok("saved 1795964400000-manual.json: 1 session".into()), Ok((Vec::new(), 0)));
        tx.send(Done::Plan("x".into(), Ok(String::new()))).unwrap();
        tx.send(saved()).unwrap();
        tx.send(saved()).unwrap();
        tx.send(saved()).unwrap();
        drop(tx);
        wait_for_saves(&mut v, &rx, area);
        assert_eq!(v.saving, 0);
        assert!(matches!(rx.try_recv(), Ok(Done::Saved(..))), "the third was not asked for here");
        assert!(rx.try_recv().is_err());
    }

    /// `s` selects the save it made, or the one it was the same as.
    #[test]
    fn the_save_a_save_line_names() {
        let n = "1795964990000-manual.json";
        assert_eq!(
            saved_name(&format!("saved {n}: 2 sessions, 5 windows, 9 panes (3 claude, 1 ssh)\n")).as_deref(),
            Some(n)
        );
        assert_eq!(saved_name(&format!("same as {n}\n")).as_deref(), Some(n));
        assert_eq!(
            saved_name(&format!("same as {n}; left out 1 pane whose row did not parse\n")).as_deref(),
            Some(n)
        );
        assert_eq!(saved_name("tmux has no pane to save"), None);
    }
}
