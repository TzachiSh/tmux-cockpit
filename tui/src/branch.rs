//! `cockpit-tui branch`: the branch popup (#246). It lists the repo's branches in
//! the shared picker and previews the selection's graph. A chosen row is an action
//! line: `switch <branch>`, `track <remote>/<branch>`, `create <name>` or, for a
//! branch another worktree holds, `goto <worktree path>` (#303).
//!
//! The popup runs every action itself ([`choose`], #228): switch, track and create
//! through git, and goto through tmux, to the pane working in that tree or a new window
//! there. A refusal is a note on this screen and the picker stays; nothing is printed.
//! A name is validated with git's own rule before anything runs.
use crate::chrome::{self, Input, Taps};
use crate::data;
use crate::data::branches::{self, Branch};
use crate::data::gitsafe;
use crate::pick::{self, Opts, Outcome, Pick, Row};
use crate::theme::{Glyphs, Theme};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, Sender, channel};
use unicode_width::UnicodeWidthStr;

/// The fewest cells a branch name has beside its age.
const NAME_MIN: usize = 12;

/// A key that is no action: the branch is held by another worktree whose path
/// cannot ride on one line.
const BUSY: &str = "busy ";

pub struct Ui {
    pub pick: Pick,
    branches: Vec<Branch>,
    dir: String,
    /// the repo's folder, for the eye
    folder: String,
    /// what the last key said, until the next one
    note: Option<String>,
    g: Glyphs,
    cache: HashMap<String, String>,
    asked: HashSet<String>,
    tx: Option<Sender<String>>,
    /// A failed action's message holds the preview: a graph arriving or a mouse event
    /// leaves it, and only the next key clears it.
    failed: bool,
}

/// The cells of two names in `room`: each whole when both fit, else neither under half of it to spare the other.
fn share(a: usize, b: usize, room: usize) -> (usize, usize) {
    if a + b <= room {
        return (a, b);
    }
    let b = b.min((room / 2).max(room.saturating_sub(a)));
    (room - b, b)
}

/// The directory name of a worktree path, for the eye.
fn leaf(d: &str) -> &str {
    d.rsplit('/').next().unwrap_or(d)
}

/// The row's key is the action line itself, exact bytes; its text is what the search looks in.
fn row(b: &Branch) -> Row {
    let key = match (&b.elsewhere, b.remote) {
        (Some(d), _) if d.starts_with('/') && !d.contains('\n') => format!("goto {d}"),
        (Some(_), _) => format!("{BUSY}{}", b.name),
        (None, true) => format!("track {}", b.name),
        (None, false) => format!("switch {}", b.name),
    };
    let held = b.elsewhere.as_deref().map_or("", leaf);
    Row {
        key: key.into_bytes(),
        text: pick::clean(&format!("{} {} {held}", b.name, b.age)),
    }
}

/// A branch in `w` cells: its mark, its name, that you are on it or the worktree that holds it, and its age. The age is whole or
/// not there, and the worktree is there when the name has the room beside it.
fn line(b: &Branch, sel: bool, w: usize, th: &Theme) -> Line<'static> {
    let marks = match (&b.elsewhere, th.g.ascii) {
        (None, _) => "  ",
        (Some(_), true) => "w ",
        (Some(_), false) => "⑂ ",
    };
    let (name, mut age) = (pick::clean(&b.name), pick::clean(&b.age));
    let w = w.saturating_sub(marks.width());
    if w < NAME_MIN + 2 + age.width() {
        age.clear();
    }
    let room = if age.is_empty() { w } else { w - age.width() - 2 };
    let held = b.elsewhere.as_deref().map(|d| pick::clean(leaf(d)));
    let here = if b.current { " (here)" } else { "" };
    let (name, held) = match held.filter(|_| room > 2 * NAME_MIN) {
        Some(held) => {
            let (a, b) = share(name.width(), held.width(), room - 1);
            (th.g.trunc_middle(&name, a), format!(" {}", th.g.trunc_middle(&held, b)))
        }
        None => (th.g.trunc_middle(&name, room.saturating_sub(here.len())), here.to_string()),
    };
    let meta = Style::new().fg(th.meta);
    let gap = " ".repeat(w.saturating_sub(name.width() + held.width() + age.width()));
    Line::from(vec![
        Span::styled(marks, meta),
        Span::styled(name, chrome::name(th, sel)),
        Span::styled(format!("{held}{gap}{age}"), meta),
    ])
}

impl Ui {
    pub fn new(dir: &str, bs: Vec<Branch>, g: &Glyphs, tx: Option<Sender<String>>) -> Self {
        let o = Opts {
            title: "Branches".into(),
            fact: String::new(),
            header: String::new(),
            preview: None,
            copy: false,
        };
        let mut u = Self {
            pick: Pick::new(bs.iter().map(row).collect(), &o, None),
            branches: bs,
            dir: dir.into(),
            folder: std::fs::canonicalize(dir)
                .map(|p| pick::clean(leaf(&p.to_string_lossy())))
                .unwrap_or_default(),
            note: None,
            g: *g,
            cache: HashMap::new(),
            asked: HashSet::new(),
            tx,
            failed: false,
        };
        u.pick.keys = help(g);
        u.pick.list_pct = 50;
        u.pick.fact = u.folder.clone();
        u.sync();
        u
    }

    /// The line under the search, then the scroll: a note, else the branch and the folder it is checked out in.
    pub fn layout(&mut self, area: Rect) {
        let on = self.branches.iter().find(|b| b.current);
        let on = on.map_or_else(|| "detached HEAD".into(), |b| pick::clean(&b.name));
        let room = self.pick.frame(area).cols().saturating_sub("On  in ".len());
        let (a, b) = share(on.width(), self.folder.width(), room);
        let g = &self.g;
        self.pick.header = self
            .note
            .clone()
            .unwrap_or_else(|| format!("On {} in {}", g.trunc_middle(&on, a), g.trunc_middle(&self.folder, b)));
        self.pick.clamp(area);
    }

    fn note(&mut self, t: &str) {
        let x = if self.g.ascii { "x" } else { "✕" };
        self.note = Some(format!("{x} {}", pick::clean(t)));
    }

    /// An action that failed: its first non-blank line is the note, and the whole
    /// text takes the preview's place until the next key brings the graph back.
    pub fn failed(&mut self, msg: &str) {
        self.note(msg.lines().find(|l| !l.trim().is_empty()).unwrap_or(msg));
        self.pick.preview = Some(msg.lines().map(pick::clean).collect::<Vec<_>>().join("\n"));
        self.failed = true;
    }

    fn selected(&self) -> Option<&Branch> {
        self.branches.get(*self.pick.shown.get(self.pick.sel)?)
    }

    /// Shows the cached graph of the selection, or asks the worker for it. A failed
    /// action's message stays until a key ([`Ui::failed`]).
    fn sync(&mut self) {
        if self.failed {
            return;
        }
        let Some(b) = self.selected() else {
            self.pick.preview = None;
            return;
        };
        let name = b.name.clone();
        if let Some(t) = self.cache.get(&name) {
            self.pick.preview = Some(t.clone());
            return;
        }
        self.pick.preview = Some(format!("{}\n", if self.g.ascii { "loading..." } else { "loading…" }));
        if self.asked.insert(name.clone())
            && let Some(tx) = &self.tx
        {
            let _ = tx.send(name);
        }
    }

    /// A graph arrived from the worker.
    pub fn feed(&mut self, branch: String, text: &str) {
        let t = text.lines().map(pick::clean).collect::<Vec<_>>().join("\n");
        self.cache.insert(branch, t);
        self.sync();
    }

    /// Nothing is chosen by a key that is no action, and a note is cleared by the next key.
    pub fn key(&mut self, k: KeyEvent, area: Rect) -> Outcome {
        self.note = None;
        self.failed = false;
        let out = if k.code == KeyCode::Enter && k.modifiers.contains(KeyModifiers::ALT) {
            self.create()
        } else {
            match self.pick.key(k, area) {
                Outcome::Choose(key) if key.starts_with(BUSY.as_bytes()) => {
                    let name = String::from_utf8_lossy(&key[BUSY.len()..]).into_owned();
                    let d = self.selected().and_then(|b| b.elsewhere.clone()).unwrap_or_default();
                    self.note(&format!("{name} is checked out in the worktree {}", leaf(&d)));
                    Outcome::Continue
                }
                o => o,
            }
        };
        self.sync();
        out
    }

    fn create(&mut self) -> Outcome {
        let q = self.pick.query.clone();
        if q.is_empty() {
            self.note("type a name before alt-Enter");
            Outcome::Continue
        } else {
            match branches::valid_name(&self.dir, &q) {
                Ok(true) => Outcome::Choose(format!("create {q}").into_bytes()),
                Ok(false) => {
                    self.note(&format!("not a valid branch name: {q}"));
                    Outcome::Continue
                }
                Err(e) => {
                    self.note(&e);
                    Outcome::Continue
                }
            }
        }
    }

    /// A tap on a row ([`Pick::tap`]).
    pub fn tap(&mut self, row: usize, area: Rect) -> Outcome {
        if self.pick.tap(row) {
            return self.key(KeyCode::Enter.into(), area);
        }
        self.sync();
        Outcome::Continue
    }

    pub fn wheel(&mut self, m: MouseEvent, area: Rect) {
        self.pick.wheel(m, area);
        self.sync();
    }
}

/// Runs git log for each branch asked of it, off the UI thread. A git past its limit gives
/// gitsafe's words for it as the branch's text (#2367).
pub fn worker(dir: String, all: Vec<Branch>) -> (Sender<String>, Receiver<(String, String)>) {
    let (tx, rx) = channel::<String>();
    let (otx, orx) = channel();
    std::thread::spawn(move || {
        while let Ok(name) = rx.recv() {
            let Some(b) = all.iter().find(|b| b.name == name) else { continue };
            if otx.send((name, branches::graph(&dir, b).unwrap_or_else(|e| e))).is_err() {
                break;
            }
        }
    });
    (tx, orx)
}

/// A checked action line: the verb and the name it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Switch(String),
    Track(String),
    Create(String),
}

/// An action line read as untrusted text: a verb from `switch track create`, one line, a
/// name git's own rule accepts, and for switch and track a ref that exists under
/// `refs/heads` or `refs/remotes`. `Err` is the line the popup shows, a git past its limit
/// included (#2367).
pub fn parse(dir: &str, line: &[u8]) -> Result<Action, String> {
    let owned = String::from_utf8_lossy(line);
    let line: &str = &owned;
    let (verb, arg) = line.split_once(' ').unwrap_or((line, ""));
    let ns = match verb {
        "switch" => "heads",
        "track" => "remotes",
        "create" => "",
        _ => return Err(format!("cockpit: unexpected action: {line}")),
    };
    let said = |e: String| format!("cockpit: {e}");
    if line.contains('\n') || !branches::valid_name(dir, arg).map_err(said)? {
        return Err(format!("cockpit: not a branch name: {arg}"));
    }
    if !ns.is_empty() && !branches::has_ref(dir, &format!("refs/{ns}/{arg}")).map_err(said)? {
        return Err(format!("cockpit: no such branch: {arg}"));
    }
    let arg = arg.to_string();
    Ok(match verb {
        "switch" => Action::Switch(arg),
        "track" => Action::Track(arg),
        _ => Action::Create(arg),
    })
}

/// Runs a chosen line in `dir`'s tree, through [`gitsafe::git_write`]. `Ok` is what git
/// said it did (`Switched to branch …`); `Err` is the parse refusal or git's own words.
pub fn act(dir: &str, line: &[u8]) -> Result<String, String> {
    let run = |args: &[&str]| gitsafe::git_write(dir, args);
    match parse(dir, line)? {
        Action::Switch(b) => run(&["switch", &b]),
        Action::Track(r) => run(&["switch", "--track", &r]),
        Action::Create(n) => run(&["switch", "-c", &n]),
    }
}

/// Where the popup came from, for goto. `scripts/tmux-branch` hands both over in the
/// environment (#228).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Origin {
    /// `COCKPIT_BRANCH_PANE`: the pane the popup came from; a new window goes beside it
    pub pane: Option<String>,
    /// `COCKPIT_BRANCH_CLIENT`: the client that pressed the key (#360), the one goto moves
    pub client: Option<String>,
}

impl Origin {
    /// The two variables; a pane that is not `%<digits>` and an empty client are none.
    pub fn from_env() -> Self {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        Origin {
            pane: var("COCKPIT_BRANCH_PANE").filter(|p| crate::board::is_pane_id(p)),
            client: var("COCKPIT_BRANCH_CLIENT").filter(|c| !c.chars().any(char::is_control)),
        }
    }
}

/// tmux reads `new-window -c` as a format, where `#(cmd)` runs cmd: `##` is a literal `#`.
/// A run of `#` before a `[` goes as it is, since tmux keeps `#[` and `##[` verbatim. Then a
/// trailing `;` goes as `\;` ([`semi_esc`], #1795). `scripts/lib/fmt.sh`'s `fesc`.
pub fn fesc(s: &str) -> String {
    let (mut out, mut run) = (String::new(), 0usize);
    for c in s.chars() {
        if c == '#' {
            run += 1;
            continue;
        }
        out.push_str(&"#".repeat(if c == '[' { run } else { 2 * run }));
        out.push(c);
        run = 0;
    }
    semi_esc(out + &"#".repeat(2 * run))
}

/// tmux reads an argument whose last character is `;` as the end of its command, so a folder or
/// a name that ends in `;` would end it there; a `\` before that `;` keeps it (#1795). Nothing
/// else changes. `scripts/lib/fmt.sh`'s `cockpit_key_arg`. `pub(crate)`: the layout restore
/// writes a pane's name with it alone, as `set -p` reads no format in a value (#1908), and the
/// hook's `session` writes a folder with it (#1624).
pub(crate) fn semi_esc(mut s: String) -> String {
    if s.ends_with(';') {
        s.insert(s.len() - 1, '\\');
    }
    s
}

/// Why tmux could not enter a folder, as [`folder_fault`] tells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderFault {
    /// Missing, or not a folder, after links are followed.
    Gone,
    /// No permission to enter it, or to reach it through its parents.
    NoEntry,
}

/// Why tmux could not enter `dir`, or `None` when it could (#1796). Read permission is not
/// needed. The error tells the faults apart, so a folder whose parent can't be searched is not
/// called gone. Any error that does not say the folder is gone, such as a link loop's, is
/// [`FolderFault::NoEntry`]. Each caller words its own line. `scripts/lib/fmt.sh`'s
/// `folder_fault`.
pub fn folder_fault(dir: &str) -> Option<FolderFault> {
    use std::io::{Error, ErrorKind};
    let enter = || -> std::io::Result<()> {
        if !std::fs::metadata(dir)?.is_dir() {
            return Err(ErrorKind::NotADirectory.into());
        }
        let path = std::ffi::CString::new(dir)?;
        // SAFETY: `path` ends in a NUL and outlives the call.
        match unsafe { libc::access(path.as_ptr(), libc::X_OK) } {
            0 => Ok(()),
            _ => Err(Error::last_os_error()),
        }
    };
    Some(match enter().err()?.kind() {
        // InvalidInput is a NUL byte, which no folder's path holds
        ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::InvalidInput => FolderFault::Gone,
        _ => FolderFault::NoEntry,
    })
}

/// The deepest of `trees` holding `dir`, so a pane in a tree nested under the checkout
/// is not a pane of the checkout. `None` when no tree holds it.
pub fn owner_of<'a>(dir: &str, trees: &'a [String]) -> Option<&'a str> {
    let holds = |w: &str| dir == w || dir.strip_prefix(w).is_some_and(|r| r.starts_with('/'));
    trees.iter().map(String::as_str).filter(|w| holds(w)).max_by_key(|w| w.len())
}

/// Goes to the worktree at `path` (#303): the agent pane working in it if there is one,
/// any pane in it, else a new window there beside the origin pane. Never a cd of an
/// existing pane. `path` must be a tree git lists for `dir`'s repo and must not be gone, and a
/// new window needs one tmux can enter ([`folder_fault`], #1796). A pane there needs the client
/// to move, and with none goto writes nothing (#2590). With no list of the panes, as tmux cut it at
/// each read or failed the call, goto writes nothing and says why ([`data::pane_dirs`], #2718).
/// `Err` is the line the popup shows.
pub fn goto(dir: &str, path: &str, from: &Origin) -> Result<String, String> {
    let trees = branches::worktree_paths(dir).map_err(|e| format!("cockpit: {e}"))?;
    if !trees.iter().any(|w| w == path) {
        return Err(format!("cockpit: not a worktree of this repository: {path}"));
    }
    let fault = folder_fault(path);
    if fault == Some(FolderFault::Gone) {
        return Err(format!("cockpit: {path} is gone · git worktree prune"));
    }
    if data::readonly() {
        return Err(format!("cockpit: COCKPIT_READONLY is set; no goto to {path}"));
    }
    let panes = data::pane_dirs().map_err(|why| format!("cockpit: cannot list the panes: {why}, press the key again"))?;
    let mine = |p: &&data::PaneDir| owner_of(&p.dir, &trees) == Some(path);
    let found = panes.iter().filter(mine).find(|p| p.agent).or_else(|| panes.iter().find(mine));
    if let Some(p) = found {
        let id = p.id.as_str();
        // A bare switch-client would move the most recently active client (#360): with no client
        // goto writes nothing and says so, as cockpit-board's need_client does (#2590)
        let Some(c) = &from.client else {
            return Err(format!("cockpit: no client to move to {path} · open the popup again"));
        };
        data::tmux_write(&["switch-client", "-c", c, "-t", id]);
        data::tmux_write(&["select-window", "-t", id]);
        data::tmux_write(&["select-pane", "-t", id]);
        return Ok(String::new());
    }
    if fault == Some(FolderFault::NoEntry) {
        return Err(format!("cockpit: {path} can't be entered"));
    }
    // new-window -t takes a window, not a pane: beside the one the popup came from
    let win = from
        .pane
        .as_deref()
        .and_then(|p| data::tmux(&["display-message", "-p", "-t", p, "#{window_id}"]));
    let win = win.map(|w| w.trim_end().to_string()).filter(|w| crate::board::is_window_id(w));
    let at = fesc(path);
    let mut args = vec!["new-window"];
    if let Some(w) = &win {
        args.extend(["-a", "-t", w]);
    }
    args.extend(["-c", &at]);
    data::tmux_write_said(&args)
        .map(|_| String::new())
        .map_err(|e| format!("cockpit: {}", e.refused_as(|_| format!("could not open a window in {path}"))))
}

/// Runs a chosen line: `goto <path>` through [`goto`], the rest through [`act`].
pub fn choose(dir: &str, line: &[u8], from: &Origin) -> Result<String, String> {
    match line.strip_prefix(b"goto ") {
        Some(p) => goto(dir, &String::from_utf8_lossy(p), from),
        None => act(dir, line),
    }
}

const USAGE: &str = "cockpit-tui branch [-C <dir>]";

pub fn parse_args(args: &[String]) -> Result<String, String> {
    match args {
        [] => Ok(".".into()),
        [f, d] if f == "-C" && !d.is_empty() => Ok(d.clone()),
        [f] if f == "-C" => Err("-C needs a directory".into()),
        [a, ..] => Err(format!("unknown argument {a}")),
    }
}

fn hints(g: &Glyphs) -> Vec<(String, String)> {
    chrome::pairs(&[
        ("Enter", "switch"),
        ("alt-Enter", "new"),
        (g.key_updown, "move"),
        ("F1", "keys"),
        ("esc", "close"),
    ])
}

/// pick's F1 help with the one key this screen adds, under Enter.
pub fn help(g: &Glyphs) -> Vec<(String, String)> {
    let mut rows = pick::help_rows(g);
    let at = rows.iter().position(|(k, _)| k == "Enter").map_or(rows.len(), |i| i + 1);
    // Enter acts here (#228); pick's own row says it opens a path
    for (k, v) in &mut rows {
        match k.as_str() {
            "Enter" => *v = "switch to it, or open its worktree".into(),
            "click" => *v = "choose a branch; a second click does what Enter does".into(),
            _ => {}
        }
    }
    rows.insert(at, ("alt-Enter".to_string(), "create a branch with the name you typed".to_string()));
    rows
}

pub fn draw(f: &mut ratatui::Frame, area: Rect, u: &Ui, th: &Theme) -> chrome::Drawn {
    let row = |i: usize, sel: bool, w: usize| line(&u.branches[i], sel, w, th);
    let look = pick::Look {
        hints: Some(hints(&th.g)),
        row: Some(&row),
        empty: Some(if u.pick.query.is_empty() {
            "No branches yet. Type a name, and alt-Enter creates it.".into()
        } else {
            format!("No branch has \"{}\". alt-Enter creates it.", u.pick.query)
        }),
        note: u.note.is_some(),
        ..Default::default()
    };
    pick::render_with(f, area, &u.pick, th, &look)
}

/// Exit 0 with nothing on stdout once an action ran (git's own line goes to stderr), 1
/// for esc, 2 for a bad argument, no repository, a git past its limit before the picker opens
/// (#2367) or no terminal. A failed action is a note, and the picker stays.
pub fn main(args: &[String]) -> i32 {
    let dir = match parse_args(args) {
        Ok(d) => d,
        Err(e) => {
            crate::out::err_line(format_args!("cockpit-tui: branch: {e}\n{USAGE}"));
            return 2;
        }
    };
    let listed = branches::is_repo(&dir).and_then(|repo| repo.then(|| branches::list(&dir)).transpose());
    let bs = match listed {
        Ok(Some(bs)) => bs,
        Ok(None) => {
            crate::out::err_line(format_args!("cockpit-tui: branch: not a git repository: {dir}"));
            return 2;
        }
        Err(e) => {
            crate::out::err_line(format_args!("cockpit-tui: branch: {e}"));
            return 2;
        }
    };
    let mut term = match pick::open_screen("branch") {
        Ok(t) => t,
        Err(rc) => return rc,
    };
    let th = Theme::load();
    let (tx, rx) = worker(dir.clone(), bs.clone());
    let mut ui = Ui::new(&dir, bs, &th.g, Some(tx));
    let from = Origin::from_env();
    let mut taps = Taps::default();
    let mut dirty = true;
    let mut acted: Option<String> = None;
    let out = loop {
        while let Ok((b, t)) = rx.try_recv() {
            ui.feed(b, &t);
            dirty = true;
        }
        if dirty {
            ui.layout(pick::screen(&term));
            if taps.draw(&mut term, |f| draw(f, f.area(), &ui, &th)).is_err() {
                break Outcome::Cancel;
            }
            dirty = false;
        }
        // short, so a graph that arrives while no key is pressed still shows
        let came = match taps.next(Some(std::time::Duration::from_millis(50))) {
            Ok(None) => continue,
            Ok(Some(came)) => came,
            Err(_) => break Outcome::Cancel,
        };
        dirty = true;
        let area = pick::screen(&term);
        let does = match came {
            Input::Key(k) => ui.key(k, area),
            Input::Row(i) => ui.tap(i, area),
            Input::Mouse(m) => {
                ui.wheel(m, area);
                Outcome::Continue
            }
            Input::Nothing | Input::Answer(_) | Input::Paste(_) => Outcome::Continue,
        };
        match does {
            Outcome::Continue => {}
            Outcome::Choose(line) => match choose(&dir, &line, &from) {
                Ok(said) => {
                    acted = Some(said);
                    break Outcome::Cancel;
                }
                Err(e) => ui.failed(&e),
            },
            o => break o,
        }
    };
    drop(term);
    crate::backend::restore(crate::backend::Screen::Tty, false);
    // git's own line, on the terminal the screen gave back, as the script printed it
    if let Some(said) = acted {
        if !said.is_empty() {
            crate::out::err_line(format_args!("{said}"));
        }
        return 0;
    }
    pick::answer(&mut std::io::stdout().lock(), &out)
}
