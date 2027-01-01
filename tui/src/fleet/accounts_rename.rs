//! The rename of an account: its folder moves from `~/.claude-<old>` to `~/.claude-<new>`, and with it every place that
//! keeps its name or its path. Only while no claude runs on the folder, whoever pays for it. All of it or nothing
//! ([`Note::run`]). One that was cut off is ended by the next start of cockpit or of the Accounts window ([`settle`]).
use crate::data::accounts::rename::{End, Kind, LOCK, Note, Place, Step, Tmux, id};
use crate::data::accounts::runs::{self, Found};
use crate::data::accounts::{self, shown};
use crate::data::agents::{proc_mark, proc_root};
use crate::data::{Reread, TmuxError, global_option, passed_on, rows_by, slot_listing, tmux_said, tmux_write_said};
use crate::store::{Held, hold};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

const CFG: &str = "@cockpit_cfg";
const POOL: &str = "@cockpit_pool";
const ENV: &str = "CLAUDE_CONFIG_DIR";

/// The tmux server of this process.
struct Live;

/// What tmux said, or that it said nothing.
fn said(e: TmuxError) -> String {
    match e {
        TmuxError::Failed(words) => format!("tmux: {words}"),
        e => e.to_string(),
    }
}

impl Tmux for Live {
    fn get(&self, place: &Place) -> Result<String, String> {
        let gone = |e: TmuxError| match e {
            // a variable that is unset, or a session or pane that ended, holds nothing, by a server that answers
            TmuxError::Failed(_) => self.server().map(|_| String::new()),
            e => Err(said(e)),
        };
        match place {
            Place::Global(o) => global_option(o),
            // none for a pane that ended
            Place::Pane(pane, o) => crate::layout::pane_read("rename read", pane, &format!("#{{{o}}}")).map(Option::unwrap_or_default),
            Place::Env(session) => {
                let of = session.as_deref().map_or(vec!["-g"], |s| vec!["-t", s]);
                let said = tmux_said(&[&["show-environment"], &of[..], &[ENV]].concat());
                let value = |v: String| {
                    v.trim_end_matches('\n')
                        .strip_prefix(&format!("{ENV}="))
                        .unwrap_or_default()
                        .to_string()
                };
                said.map(value).or_else(gone)
            }
        }
    }

    fn set(&self, place: &Place, value: &str) -> Result<(), String> {
        let text = crate::branch::semi_esc(value.to_string());
        let args = match place {
            Place::Global(o) => vec!["set-option", "-g", "--", o, &text],
            Place::Pane(pane, o) => vec!["set-option", "-pq", "-t", pane, "--", o, &text],
            Place::Env(None) => vec!["set-environment", "-g", ENV, &text],
            Place::Env(Some(s)) => vec!["set-environment", "-t", s, ENV, &text],
        };
        let wrote = tmux_write_said(&args).map_err(|e| format!("tmux: {e}"));
        // a pane or session that ended has nothing to change, and a late write can have landed
        match self.get(place)? {
            now if now == value || now.is_empty() => Ok(()),
            _ => Err(wrote.err().unwrap_or_else(|| "tmux did not take a new value".into())),
        }
    }

    fn server(&self) -> Result<String, String> {
        let pid = tmux_said(&["display-message", "-p", "#{pid}"]).map_err(said)?;
        proc_mark(&proc_root(), pid.trim_end()).ok_or_else(|| "cockpit can't tell which tmux server this is".into())
    }
}

fn var(k: &str) -> Option<String> {
    std::env::var(k).ok()
}

fn root() -> Result<PathBuf, String> {
    crate::msg::state_root(var("XDG_STATE_HOME").as_deref(), var("HOME").as_deref())
}

/// `path` as a message shows it.
fn short(path: &Path) -> String {
    crate::store::home_path(&crate::store::shown(path))
}

fn server_pid() -> Option<u32> {
    passed_on(&["pid"]).ok()?[0].parse().ok()
}

/// Where `pane` is, its window or the pane itself when tmux doesn't say. None for one that ended.
fn place_of(pane: &str) -> Option<String> {
    let window = crate::layout::pane_read("rename read", pane, "#{window_index}");
    window.map_or(Some(format!("pane {pane}")), |w| Some(format!("window {}", w?)))
}

/// What each claude on the folder is called: those of `found`, and the agents in the panes `on`, one for a pane.
fn called(found: &Found, on: &[String]) -> Vec<String> {
    let server = server_pid();
    let agents = crate::data::agents_paid(&[]).unwrap_or_default();
    let in_pane = |pane: &str, at: String| {
        let name = agents.iter().find(|a| a.id == pane);
        format!("{} ({at})", name.map_or("a Claude".into(), crate::data::Pane::called))
    };
    let mut panes: Vec<&str> = on.iter().map(String::as_str).collect();
    let mut all: Vec<String> = on.iter().map(|p| in_pane(p, place_of(p).unwrap_or(format!("pane {p}")))).collect();
    for c in &found.claudes {
        let here = c.pane.as_ref().filter(|(s, _)| Some(*s) == server).map(|(_, p)| p.as_str());
        if let Some((pane, at)) = here.and_then(|p| Some((p, place_of(p)?))) {
            if !panes.contains(&pane) {
                panes.push(pane);
                all.push(in_pane(pane, at));
            }
            continue;
        }
        let place = if c.pane.is_some() { "in another tmux" } else { "outside tmux" };
        let cwd = c.cwd.as_deref().map_or(String::new(), |d| format!(", in {}", short(d)));
        all.push(format!("a Claude {place}, pid {}{cwd}", c.pid));
    }
    all
}

/// "a, b and c", and of more than four the first three with a count of the rest.
fn listed(all: &[String]) -> String {
    match all {
        [a, b, c, _, _, ..] => format!("{a}, {b}, {c} and {} more", all.len() - 3),
        [rest @ .., last] if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => all.concat(),
    }
}

/// Who runs on `folder`, whoever pays, and why that stops a rename of account `name`. The processes name one outside tmux, and
/// the panes' record one in a sandbox, whose process says nothing here.
fn free(name: &str, folder: &Path) -> Result<Found, String> {
    let found = runs::on(folder)?;
    // a rename that was cut off can have left a name that is no account, which no pane is listed for
    let known = accounts::read()?.accounts.iter().any(|(n, _)| n == name);
    let on = if known { crate::data::agents_in(name)? } else { vec![] };
    match called(&found, &on) {
        all if all.is_empty() => Ok(found),
        all => {
            let end = if all.len() == 1 { "End it first" } else { "End them first" };
            Err(format!("{} is in use: {}. {end}", shown(name), listed(&all)))
        }
    }
}

/// Why panes that account `name` pays for stop its rename: its token's file moves.
fn pays(name: &str) -> Result<(), String> {
    let rows = slot_listing(
        "rename bills",
        "#{pane_id}\u{1f}#{@cockpit_bill}\u{1f}#{@cockpit_claude_pid}\u{1f}#{@cockpit_agent_cmd}\u{1f}#{pane_pid}",
        '\u{1f}',
    );
    let rows = rows.map_err(crate::data::listing_why)?;
    let paid = rows.iter().filter_map(|r| {
        let f: Vec<&str> = r.split('\u{1f}').collect();
        let [pane, bill, claude, stored, pid] = f[..] else { return None };
        (bill == name && !crate::data::agents::claude_ended(claude, stored, pid)).then_some(pane)
    });
    let agents = crate::data::agents_paid(&[]).unwrap_or_default();
    let name_of = |p: &str| agents.iter().find(|a| a.id == p).map_or(p.to_string(), crate::data::Pane::called);
    let all: Vec<String> = paid.map(name_of).collect();
    match all.is_empty() {
        true => Ok(()),
        false => Err(format!(
            "{} pays for {}. Change the account of {} first",
            shown(name),
            listed(&all),
            if all.len() == 1 { "that agent" } else { "those agents" }
        )),
    }
}

/// Held for a whole rename, so that no other window takes a running one for one that was cut off.
fn alone(root: &Path) -> Result<Held, String> {
    crate::store::own_leaf(root, crate::store::euid())?;
    let open = std::fs::File::options().create(true).append(true).open(root.join(LOCK));
    open.and_then(|f| hold(f, libc::LOCK_EX, Duration::from_millis(200)))
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::WouldBlock => "another window renames an account right now. Try again in a moment".into(),
            _ => format!("cannot lock the rename: {e}"),
        })
}

/// [`rename`] for the picker: one that could not end is told under the list, as no other name helps it.
pub(super) fn picked(old: &str, new: &str) -> Result<Vec<String>, String> {
    rename(old, new).or_else(|why| match root().and_then(|r| Note::read(&r)) {
        Ok(None) => Err(why),
        _ => Ok(sentences(&why)),
    })
}

/// `text` by its sentences, each whole in the picker however low it is.
pub(super) fn sentences(text: &str) -> Vec<String> {
    let text = format!("{text}.");
    text.split_inclusive(". ").map(|s| s.trim_end().to_string()).collect()
}

/// Ends a rename that was cut off, when there is one: what came of it. Err when it has to wait, and why.
pub(super) fn settle() -> Result<Option<String>, String> {
    let root = root()?;
    if crate::data::readonly() || Note::read(&root)?.is_none() {
        return Ok(None);
    }
    let _alone = alone(&root)?;
    settled(&root)
}

fn settled(root: &Path) -> Result<Option<String>, String> {
    let Some(note) = Note::read(root)? else { return Ok(None) };
    let (old, new) = (shown(&note.old), shown(&note.new));
    let home = accounts::home()?;
    let at = |n: &str| accounts::folder_of(&home, n);
    // another folder with the old name stays as it is, whoever runs there
    let names = match note.folder() {
        Ok(own) if own.taken() => vec![&note.new],
        _ => vec![&note.old, &note.new],
    };
    let waits = |why: String| format!("a rename of {old} to {new} was cut off and waits. {why}");
    for n in names {
        free(n, &at(n)).map_err(waits)?;
    }
    let _saves = crate::layout::held_saves().map_err(waits)?;
    let _settings = crate::settings::saved::held().map_err(waits)?;
    Ok(Some(match note.settle(root, &Live)? {
        End::Done => format!("{old} is now {new}"),
        End::Forward => format!(
            "{old} is now {new}, with its login and conversations. {} is there again, a new folder that was made since. \
             Look into it, and delete it when you don't need it",
            short(&at(&note.old))
        ),
        End::Back => format!("a rename of {old} was cut off. It was put back"),
    }))
}

/// `file`'s text, None when it is not there. A link is not followed: what it leads to is not the account's.
fn text(file: &Path) -> Result<Option<String>, String> {
    let unread = |e: std::io::Error| format!("{} cannot be read: {e}", short(file));
    match file.symlink_metadata() {
        Ok(m) if m.is_file() => std::fs::read_to_string(file).map(Some).map_err(unread),
        Err(e) if !matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Err(unread(e)),
        _ => Ok(None),
    }
}

/// Every place that keeps the account's name or path, as the steps of `note`, with what the result has to name beside them.
struct Plan {
    note: Note,
    says: Vec<String>,
}

impl Plan {
    /// A file of cockpit's own that is named after the account. One that an account of the new name left goes out of the way.
    fn file(&mut self, from: PathBuf, to: PathBuf) -> Result<(), String> {
        if id(&to)?.is_some() {
            let aside = to.with_file_name(format!(".{}.old", to.file_name().unwrap_or_default().to_string_lossy()));
            let _ = std::fs::remove_file(&aside);
            self.note.leftovers.push(aside.clone());
            self.note.steps.push(Step::Move {
                from: to.clone(),
                to: aside,
            });
        }
        if id(&from)?.is_some() {
            self.note.steps.push(Step::Move { from, to });
        }
        Ok(())
    }

    /// Whether `text`, of what `what` names, changes. Err when the new name is in it already: it could not be told from the
    /// one that the rename writes, so the rename could not go back.
    fn changes(&self, kind: Kind, text: &str, what: &str) -> Result<bool, String> {
        let now = self.note.turned(kind, text, false);
        match now.is_some() && self.note.turned(kind, text, true).is_some() {
            true => Err(format!("{what} names {} already. Take that out first", shown(&self.note.new))),
            false => Ok(now.is_some()),
        }
    }

    /// The file `now`, which will be at `then`.
    fn text(&mut self, now: &Path, then: PathBuf, kind: Kind) -> Result<(), String> {
        if let Some(t) = text(now)?
            && self.changes(kind, &t, &short(now))?
        {
            self.note.steps.push(Step::Text { file: then, kind });
        }
        Ok(())
    }

    fn tmux(&mut self, place: Place, kind: Kind, was: &str, what: &str) -> Result<(), String> {
        if self.changes(kind, was, what)? {
            self.note.steps.push(Step::Tmux { place, kind });
        }
        Ok(())
    }

    /// Whether `text` has the old folder in it.
    fn names(&self, text: &str) -> bool {
        self.note.turned(Kind::Paths, text, false).is_some()
    }
}

/// The most of a file that is read only to see whether it names the folder.
const READ_MAX: u64 = 1 << 20;

/// The folders of an account that hold what the user wrote, beside the files at its top.
const WRITTEN: [&str; 8] = [
    "agents",
    "commands",
    "hooks",
    "output-styles",
    "rules",
    "skills",
    "themes",
    "workflows",
];

/// Each link in `dir`, and each file at its top or in [`WRITTEN`]. Of the conversations only the folders of projects are
/// looked at, for one that is a link, and no link is followed.
fn inside(dir: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let (mut links, mut files) = (vec![], vec![]);
    let mut todo = vec![(dir.to_path_buf(), true)];
    while let Some((d, written)) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let (Ok(kind), name) = (e.file_type(), e.file_name()) else {
                continue;
            };
            let top = d == dir;
            if kind.is_symlink() {
                links.push(e.path());
            } else if kind.is_dir() && d != dir.join("projects") {
                let ours = if top { WRITTEN.iter().any(|w| name == *w) } else { written };
                todo.push((e.path(), ours));
            } else if kind.is_file() && written {
                files.push(e.path());
            }
        }
    }
    (links, files)
}

/// What is in the account's folder `at` and has its path: the files that Claude Code reads are corrected, and the user's own
/// named.
fn plan_inside(p: &mut Plan, at: &Path, to: &Path) -> Result<(), String> {
    let corrected = [
        ".claude.json",
        "settings.json",
        "settings.local.json",
        "plugins/installed_plugins.json",
        "plugins/known_marketplaces.json",
    ];
    // one that a linked folder leads to is somebody else's, as another account's list of plugins
    let real = std::fs::canonicalize(at).map_err(|e| format!("{} cannot be read: {e}", short(at)))?;
    let ours = |f: &Path| {
        let here = f.parent().and_then(|d| std::fs::canonicalize(d).ok());
        here.is_none_or(|d| d.starts_with(&real))
    };
    let mut strange: Vec<PathBuf> = corrected.iter().map(|f| at.join(f)).filter(|f| !ours(f)).collect();
    for f in corrected.iter().filter(|f| ours(&at.join(f))) {
        p.text(&at.join(f), to.join(f), Kind::Paths)?;
    }
    for d in std::fs::read_dir(at.join("rm-guard")).into_iter().flatten().flatten() {
        let (now, then) = (d.path().join("rm"), to.join("rm-guard").join(d.file_name()).join("rm"));
        if !ours(&now) {
            strange.push(now);
            continue;
        }
        let steps = p.note.steps.len();
        p.text(&now, then.clone(), Kind::Guard)?;
        if steps == p.note.steps.len() && text(&now)?.is_some_and(|t| p.names(&t)) {
            p.says.push(format!(
                "{} still has the old folder, as cockpit doesn't know its form",
                short(&then)
            ));
        }
    }
    let (links, files) = inside(at);
    let moved = |f: &Path| to.join(f.strip_prefix(at).unwrap_or(f));
    for l in &links {
        let target = std::fs::read_link(l).unwrap_or_default();
        if target.to_str().is_some_and(|t| p.names(t)) {
            p.note.steps.push(Step::Link { at: moved(l) });
        }
    }
    let skip = |f: &Path| {
        let name = f.file_name().unwrap_or_default().to_string_lossy().into_owned();
        corrected.iter().any(|c| at.join(c) == f && !f.is_symlink() && ours(f)) || name.ends_with(".jsonl") || name.contains("backup")
    };
    // a file that a link leads to belongs to the user, as one in a folder of dotfiles does
    let linked = links.iter().filter(|l| l.parent() == Some(at) && l.is_file());
    let holds = |f: &&PathBuf| {
        let small = std::fs::metadata(f).is_ok_and(|m| m.len() <= READ_MAX);
        !skip(f) && small && std::fs::read_to_string(f).is_ok_and(|t| p.names(&t))
    };
    let mut still: Vec<String> = files
        .iter()
        .chain(linked)
        .chain(&strange)
        .filter(holds)
        .map(|f| short(&moved(f)))
        .collect();
    still.sort();
    if !still.is_empty() {
        let (names, have) = (listed(&still), if still.len() == 1 { "has" } else { "have" });
        p.says
            .push(format!("{names} still {have} the old folder. Write {} there", short(to)));
    }
    Ok(())
}

/// Why a link in another account's folder that leads into the folder of account `old` stops the rename to `new`: a claude of that
/// account would lose what the link leads to, such as its conversations, as it runs. Cockpit makes no such link.
fn shared(home: &str, old: &str, new: &str) -> Result<(), String> {
    let (folder, then) = (accounts::folder_of(home, old), accounts::folder_of(home, new));
    let real = std::fs::canonicalize(&folder).map_err(|e| format!("cannot read {}: {e}", short(&folder)))?;
    // where the link `l` has to lead after the rename, None when it doesn't lead into the folder
    let leads = |l: &Path| {
        let named = std::fs::read_link(l).is_ok_and(|to| to.components().any(|c| Some(c.as_os_str()) == folder.file_name()));
        let lands = std::fs::canonicalize(l).ok();
        let within = lands.as_deref().and_then(|at| at.strip_prefix(&real).ok());
        // a folder that is itself a link moves as one, and what it leads to stays
        (named || (within.is_some() && !folder.is_symlink())).then(|| match within {
            Some(w) if w != Path::new("") => then.join(w),
            _ => then.clone(),
        })
    };
    let known = accounts::read()?;
    for (name, dir) in known.accounts.iter().filter(|(n, _)| n != old) {
        for l in inside(dir).0 {
            if let Some(to) = leads(&l) {
                return Err(format!(
                    "{} uses this folder by the link {}. End its agents, remove the link, rename, then link again to {}",
                    shown(name),
                    short(&l),
                    short(&to)
                ));
            }
        }
    }
    // one that is itself a link to the folder is no account of its own, so the list has passed it over
    for (l, _) in &known.skipped {
        if let Some(to) = l.is_symlink().then(|| leads(l)).flatten() {
            return Err(format!(
                "{} is a link to this folder. End the agents that use it, remove the link, rename, then link again to {}",
                short(l),
                short(&to)
            ));
        }
    }
    Ok(())
}

/// The whole plan. `settings` is cockpit's settings file, and `saves` the saved layouts.
fn plan(root: &Path, home: &str, old: &str, new: &str, settings: Option<&Path>, saves: &[PathBuf]) -> Result<Plan, String> {
    let real = std::fs::canonicalize(home).map_err(|e| format!("the home folder cannot be read: {e}"))?;
    let real = real.to_str().ok_or("the home folder's name is not UTF-8")?;
    let (from, to) = (accounts::folder_of(home, old), accounts::folder_of(home, new));
    let spell = |h: &str| {
        (
            accounts::folder_of(h, old).display().to_string(),
            accounts::folder_of(h, new).display().to_string(),
        )
    };
    let mut spelled = vec![spell(home)];
    spelled.extend(Some(spell(real)).filter(|s| *s != spelled[0]));
    let mut p = Plan {
        note: Note {
            old: old.into(),
            new: new.into(),
            spelled,
            server: Live.server()?,
            steps: vec![Step::Folder {
                from: from.clone(),
                to: to.clone(),
                id: id(&from)?.ok_or_else(|| format!("{} is gone", short(&from)))?,
            }],
            leftovers: vec![],
        },
        says: vec![],
    };
    plan_inside(&mut p, &from, &to)?;
    let kept = root.join(accounts::DIR);
    for end in ["", ".closed", ".model"] {
        p.file(kept.join(format!("{old}{end}")), kept.join(format!("{new}{end}")))?;
    }
    for (n, end) in [(old, "due"), (old, "ask"), (new, "due"), (new, "ask")] {
        p.note.leftovers.push(kept.join(format!("{n}.{end}")));
    }
    p.file(super::accounts_token::path_for(old)?, super::accounts_token::path_for(new)?)?;
    for f in saves {
        p.text(f, f.clone(), Kind::Paths)?;
    }
    if let Some(f) = settings {
        p.text(f, f.into(), Kind::Settings)?;
    }
    for (option, kind) in [(POOL, Kind::Pool), (crate::settings::saved::MARK, Kind::Mark)] {
        p.tmux(Place::Global(option.into()), kind, &global_option(option)?, option)?;
    }
    let rows = slot_listing("rename panes", &format!("#{{pane_id}}\u{1f}#{{{CFG}}}"), '\u{1f}').map_err(crate::data::listing_why)?;
    for (pane, cfg) in rows.iter().filter_map(|r| r.split_once('\u{1f}')) {
        p.tmux(Place::Pane(pane.into(), CFG.into()), Kind::Paths, cfg, CFG)?;
    }
    let sessions = rows_by(
        tmux_said,
        &["list-sessions"],
        "#{session_id}",
        "rename sessions",
        "list of sessions",
    )
    .map_err(|e| match e {
        Reread::Tmux(e) => said(e),
        Reread::Cut(why) | Reread::Bad(why) => why,
    })?;
    for s in std::iter::once(None).chain(sessions.into_iter().map(Some)) {
        let place = Place::Env(s);
        let was = Live.get(&place)?;
        p.tmux(place, Kind::Paths, &was, ENV)?;
    }
    Ok(p)
}

/// Each line of the user's tmux.conf that still names the account, which cockpit never edits.
fn conf_lines(note: &Note) -> Vec<String> {
    let unread = |file: &str| format!("{file} couldn't be read. If it still says {}, write {} there", note.old, note.new);
    let Ok(files) = passed_on(&["config_files"]) else {
        return vec![unread("Your tmux.conf")];
    };
    let mut says = vec![];
    for file in files[0].split(',').filter(|f| !f.is_empty()) {
        let text = match std::fs::read(file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                says.push(unread(&short(Path::new(file))));
                continue;
            }
        };
        for (i, line) in String::from_utf8_lossy(&text).lines().enumerate() {
            let line = line.trim();
            let word = |w: &str| w.trim_matches(|c| c == '"' || c == '\'') == note.old;
            let pool = line.split_once(POOL).is_some_and(|(_, v)| v.split_whitespace().any(word));
            let folder = line.contains(ENV) && note.turned(Kind::Paths, line, false).is_some();
            if !line.starts_with('#') && (pool || folder) {
                says.push(format!(
                    "{} line {} still says {}. Write {} there",
                    short(Path::new(file)),
                    i + 1,
                    note.old,
                    note.new
                ));
            }
        }
    }
    says
}

/// Renames account `old` to `new`: what to tell the user, the result first. Err says why nothing has changed.
pub(super) fn rename(old: &str, new: &str) -> Result<Vec<String>, String> {
    if crate::data::readonly() {
        return Err("COCKPIT_READONLY is set, so nothing is changed".into());
    }
    let (home, root) = (accounts::home()?, root()?);
    if old == accounts::MAIN {
        return Err("main can't be renamed: its folder is Claude Code's own".into());
    }
    let _alone = alone(&root)?;
    settled(&root)?;
    if let Some(why) = accounts::name_refused(&home, new) {
        return Err(why);
    }
    let known = accounts::read()?;
    if !known.accounts.iter().any(|(n, _)| n == old) {
        return Err(known.with_pool_note(format!("there is no account {old}")));
    }
    let at = accounts::folder_of(&home, old);
    let found = free(old, &at)?;
    pays(old)?;
    shared(&home, old, new)?;
    let _asks = accounts::usage::hold_asks(&root, old)?;
    let saves = crate::layout::held_saves()?;
    let (_settings, settings) = crate::settings::saved::held()?;
    let files = saves.as_ref().map_or(&[][..], |(files, _)| files);
    let p = plan(&root, &home, old, new, settings.as_deref(), files)?;
    let ours = |d: &str| p.note.spelled.iter().any(|(o, _)| o == d.trim_end_matches('/'));
    p.note.run(&root, &Live, || {
        crate::poll::end_dirs(ours)?;
        pays(old)?;
        free(old, &at).map(drop)
    })?;
    let mut says = vec![format!("{} is now {}.", shown(old), shown(new))];
    let left = p.says.iter().cloned().chain(conf_lines(&p.note));
    says.extend(left.map(|s| s + "."));
    let server = server_pid();
    let shells = found
        .shells
        .iter()
        .filter_map(|s| s.pane.as_ref().filter(|(n, _)| Some(*n) == server));
    let mut places: Vec<String> = shells.filter_map(|(_, p)| place_of(p)).collect();
    places.dedup();
    for place in places {
        says.push(format!(
            "The shell in {place} still points at {}. A Claude started there makes that folder again, empty.",
            short(&at)
        ));
    }
    Ok(says)
}
