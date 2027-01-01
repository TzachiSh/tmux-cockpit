//! The rename of an account: its folder moves from `~/.claude-<old>` to `~/.claude-<new>`, and with it every place that
//! keeps its name or its path. Only while no claude runs on the folder, whoever pays for it. All of it or nothing
//! ([`Note::run`]). One that was cut off is ended by the next start of cockpit or of the Accounts window ([`settle`]).
use crate::data::accounts::rename::{Note, Place, Step, Tmux, moved_guard, moved_paths};
use crate::data::accounts::runs::{self, Found};
use crate::data::accounts::{self, shown};
use crate::data::{TmuxError, global_option, slot_listing, tmux_said, tmux_write_said};
use crate::store::{Held, hold};
use std::path::{Path, PathBuf};
use std::time::Duration;

const CFG: &str = "@cockpit_cfg";
const POOL: &str = "@cockpit_pool";
const ENV: &str = "CLAUDE_CONFIG_DIR";

/// The tmux server of this process.
struct Live;

impl Tmux for Live {
    fn get(&self, place: &Place) -> Result<String, String> {
        let gone = |e: TmuxError| match e {
            // a variable that is unset, or a session or pane that ended, holds nothing
            TmuxError::Failed(_) => Ok(String::new()),
            e => Err(format!("tmux: {e}")),
        };
        match place {
            Place::Global(o) => global_option(o),
            Place::Pane(pane, o) => {
                let said = tmux_said(&["display-message", "-p", "-t", pane, &format!("#{{{o}}}")]);
                said.map(|v| v.trim_end_matches('\n').into()).or_else(gone)
            }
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

    fn server(&self) -> String {
        tmux_said(&["display-message", "-p", "#{pid} #{start_time}"]).map_or(String::new(), |s| s.trim_end().into())
    }
}

/// Where the account is and was, in each way its path can be spelled.
struct Folders {
    old: PathBuf,
    new: PathBuf,
    spelled: Vec<(String, String)>,
}

impl Folders {
    fn of(home: &str, old: &str, new: &str) -> Result<Folders, String> {
        let real = std::fs::canonicalize(home).map_err(|e| format!("the home folder cannot be read: {e}"))?;
        let real = real.to_str().ok_or("the home folder's name is not UTF-8")?;
        let at = |home: &str, n: &str| accounts::folder_of(home, n);
        let mut spelled = vec![];
        for home in [home, real] {
            let pair = (at(home, old).display().to_string(), at(home, new).display().to_string());
            if !spelled.contains(&pair) {
                spelled.push(pair);
            }
        }
        Ok(Folders {
            old: at(home, old),
            new: at(home, new),
            spelled,
        })
    }

    /// `value` at the new folder, when it is the old one.
    fn moved(&self, value: &str) -> Option<String> {
        let value = value.trim_end_matches('/');
        self.spelled.iter().find(|(old, _)| old == value).map(|(_, new)| new.clone())
    }

    /// `text` with what `by` makes of each spelling, when that changes it.
    fn rewritten(&self, text: &str, by: fn(&str, &str, &str) -> Option<String>) -> Option<String> {
        let all = self.spelled.iter().fold(None, |t: Option<String>, (old, new)| {
            by(t.as_deref().unwrap_or(text), old, new).or(t)
        });
        all.filter(|t| t != text)
    }
}

/// `pool` with the account's new name in place of the old one.
fn pool_with(pool: &str, old: &str, new: &str) -> String {
    if !pool.split_whitespace().any(|n| n == old) {
        return pool.into();
    }
    let names: Vec<&str> = pool.split_whitespace().map(|n| if n == old { new } else { n }).collect();
    names.join(" ")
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
    tmux_said(&["display-message", "-p", "#{pid}"]).ok()?.trim_end().parse().ok()
}

fn window_of(pane: &str) -> Option<String> {
    let said = tmux_said(&["display-message", "-p", "-t", pane, "#{window_index}"]).ok()?;
    Some(said.trim_end().to_string()).filter(|w| !w.is_empty())
}

/// What `found` calls each claude, one for a pane.
fn called(found: &Found) -> Vec<String> {
    let server = server_pid();
    let agents = crate::data::agents_paid(&[]).unwrap_or_default();
    let mut panes: Vec<&str> = vec![];
    let mut all = vec![];
    for c in &found.claudes {
        let here = c.pane.as_ref().filter(|(s, _)| Some(*s) == server).map(|(_, p)| p.as_str());
        if let Some((pane, window)) = here.and_then(|p| Some((p, window_of(p)?))) {
            if !panes.contains(&pane) {
                panes.push(pane);
                let name = agents
                    .iter()
                    .find(|a| a.id == pane)
                    .map_or("a Claude".into(), crate::data::Pane::called);
                all.push(format!("{name} (window {window})"));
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

/// Who runs on `folder`, and why that stops a rename of account `name`.
fn free(name: &str, folder: &Path) -> Result<Found, String> {
    let found = runs::on(folder)?;
    match called(&found) {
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
        "#{pane_id}\u{1f}#{@cockpit_claude_pid}\u{1f}#{@cockpit_bill}",
        '\u{1f}',
    );
    let rows = rows.map_err(crate::data::listing_why)?;
    let paid = rows.iter().filter_map(|r| {
        let f: Vec<&str> = r.split('\u{1f}').collect();
        let [pane, claude, bill] = f[..] else { return None };
        let ended = crate::data::agents::split_key(claude).is_some() && !crate::data::agents::alive(claude);
        (bill == name && !ended).then_some(pane)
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
    let open = std::fs::File::options().create(true).append(true).open(root.join("rename.lock"));
    open.and_then(|f| hold(f, libc::LOCK_EX, Duration::ZERO))
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::WouldBlock => "another window renames an account right now. Try again in a moment".into(),
            _ => format!("cannot lock the rename: {e}"),
        })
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
    for n in [&note.old, &note.new] {
        free(n, &accounts::folder_of(&home, n)).map_err(|why| format!("a rename of {old} to {new} was cut off and waits. {why}"))?;
    }
    let _saves = crate::layout::held_saves()?;
    Ok(Some(match note.settle(root, &Live)? {
        true => format!("{old} is now {new}"),
        false => format!("a rename of {old} was cut off. It was put back"),
    }))
}

/// `file`'s text, None when it is not there. A link is not followed: what it leads to is not the account's.
fn text(file: &Path) -> Result<Option<String>, String> {
    if !file.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Ok(None);
    }
    std::fs::read_to_string(file)
        .map(Some)
        .map_err(|e| format!("{} cannot be read: {e}", short(file)))
}

/// The steps, in their order, with what the result has to name beside them. What holds the files still is given back too.
struct Plan {
    steps: Vec<Step>,
    leftovers: Vec<PathBuf>,
    says: Vec<String>,
}

impl Plan {
    /// A file of cockpit's own that is named after the account. One that an account of the new name left goes out of the way.
    fn file(&mut self, from: PathBuf, to: PathBuf) {
        let there = |p: &Path| p.symlink_metadata().is_ok();
        if there(&to) {
            let aside = to.with_file_name(format!(".{}.old", to.file_name().unwrap_or_default().to_string_lossy()));
            let _ = std::fs::remove_file(&aside);
            self.leftovers.push(aside.clone());
            self.steps.push(Step::Move {
                from: to.clone(),
                to: aside,
            });
        }
        if there(&from) {
            self.steps.push(Step::Move { from, to });
        }
    }

    fn text(&mut self, file: PathBuf, was: String, now: Option<String>) {
        if let Some(now) = now {
            self.steps.push(Step::Text { file, was, now });
        }
    }

    fn tmux(&mut self, place: Place, was: String, now: Option<String>) {
        if let Some(now) = now.filter(|n| *n != was) {
            self.steps.push(Step::Tmux { place, was, now });
        }
    }
}

/// Every place that keeps the account's name or path. `tokens` is where the setup-tokens are.
fn plan(root: &Path, at: &Folders, old: &str, new: &str, saves: &[PathBuf]) -> Result<Plan, String> {
    let mut p = Plan {
        steps: vec![Step::Move {
            from: at.old.clone(),
            to: at.new.clone(),
        }],
        leftovers: vec![],
        says: vec![],
    };
    for f in ["plugins/installed_plugins.json", "plugins/known_marketplaces.json"] {
        if let Some(was) = text(&at.old.join(f))? {
            let now = at.rewritten(&was, moved_paths);
            p.text(at.new.join(f), was, now);
        }
    }
    for d in std::fs::read_dir(at.old.join("rm-guard")).into_iter().flatten().flatten() {
        let Some(was) = text(&d.path().join("rm"))? else { continue };
        let now = at.rewritten(&was, moved_guard);
        let file = at.new.join("rm-guard").join(d.file_name()).join("rm");
        if now.is_none() && at.spelled.iter().any(|(o, _)| was.contains(o.as_str())) {
            p.says.push(format!(
                "{} still has the old folder, as cockpit doesn't know its form",
                short(&file)
            ));
        }
        p.text(file, was, now);
    }
    let kept = root.join(accounts::DIR);
    for end in ["", ".closed", ".model"] {
        p.file(kept.join(format!("{old}{end}")), kept.join(format!("{new}{end}")));
    }
    for (n, end) in [(old, "due"), (old, "ask"), (new, "due"), (new, "ask")] {
        p.leftovers.push(kept.join(format!("{n}.{end}")));
    }
    p.file(super::accounts_token::path_for(old)?, super::accounts_token::path_for(new)?);
    for f in saves {
        if let Some(was) = text(f)? {
            let now = at.rewritten(&was, moved_paths);
            p.text(f.clone(), was, now);
        }
    }
    let pool = global_option(POOL)?;
    p.tmux(Place::Global(POOL.into()), pool.clone(), Some(pool_with(&pool, old, new)));
    let mark = crate::settings::saved::MARK;
    let was = global_option(mark)?;
    let now = crate::settings::saved::mark_with_pool(&was, &|v| pool_with(v, old, new));
    p.tmux(Place::Global(mark.into()), was, now);
    let rows = slot_listing("rename panes", &format!("#{{pane_id}}\u{1f}#{{{CFG}}}"), '\u{1f}').map_err(crate::data::listing_why)?;
    for (pane, cfg) in rows.iter().filter_map(|r| r.split_once('\u{1f}')) {
        p.tmux(Place::Pane(pane.into(), CFG.into()), cfg.into(), at.moved(cfg));
    }
    let sessions = tmux_said(&["list-sessions", "-F", "#{session_id}"]).map_err(|e| format!("tmux gave no sessions: {e}"))?;
    for s in std::iter::once(None).chain(sessions.lines().map(|s| Some(s.to_string()))) {
        let place = Place::Env(s);
        let was = Live.get(&place)?;
        let now = at.moved(&was);
        p.tmux(place, was, now);
    }
    Ok(p)
}

/// Each line of the user's tmux.conf that still names the account, which cockpit never edits.
fn conf_lines(at: &Folders, old: &str, new: &str) -> Vec<String> {
    let files = tmux_said(&["display-message", "-p", "#{config_files}"]).unwrap_or_default();
    let mut says = vec![];
    for file in files.trim_end().split(',').filter(|f| !f.is_empty()) {
        let text = std::fs::read(file).unwrap_or_default();
        for (i, line) in String::from_utf8_lossy(&text).lines().enumerate() {
            let line = line.trim();
            let word = |w: &str| w.trim_matches(|c| c == '"' || c == '\'') == old;
            let pool = line.split_once(POOL).is_some_and(|(_, v)| v.split_whitespace().any(word));
            let folder = at.spelled.iter().any(|(o, _)| line.contains(o.as_str())) || line.contains(&format!("~/.claude-{old}"));
            if !line.starts_with('#') && (pool || line.contains(ENV) && folder) {
                says.push(format!(
                    "{} line {} still says {old}. Write {new} there",
                    short(Path::new(file)),
                    i + 1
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
    let at = Folders::of(&home, old, new)?;
    if !at.old.is_dir() {
        return Err(format!("{} is gone", short(&at.old)));
    }
    let found = free(old, &at.old)?;
    pays(old)?;
    let _asks = accounts::usage::hold_asks(&root, old)?;
    let saves = crate::layout::held_saves()?;
    let (_settings, pool) = crate::settings::saved::with_pool(&|v| pool_with(v, old, new))?;
    let mut p = plan(&root, &at, old, new, saves.as_ref().map_or(&[], |(files, _)| files))?;
    if let Some((file, was, now)) = pool {
        p.text(file, was, Some(now));
    }
    let note = Note {
        old: old.into(),
        new: new.into(),
        server: Live.server(),
        steps: p.steps,
        leftovers: p.leftovers,
    };
    note.run(&root, &Live, || {
        crate::poll::end_dirs(|d| at.moved(d).is_some())?;
        free(old, &at.old).map(drop)
    })?;
    let mut says = vec![format!("{} is now {}.", shown(old), shown(new))];
    says.extend(p.says.into_iter().map(|s| s + "."));
    says.extend(conf_lines(&at, old, new).into_iter().map(|s| s + "."));
    let server = server_pid();
    let shells = found
        .shells
        .iter()
        .filter_map(|s| s.pane.as_ref().filter(|(n, _)| Some(*n) == server));
    let mut windows: Vec<String> = shells.filter_map(|(_, p)| window_of(p)).collect();
    windows.dedup();
    for w in windows {
        says.push(format!(
            "The shell in window {w} still points at {}. A Claude started there makes that folder again, empty.",
            short(&at.old)
        ));
    }
    Ok(says)
}
