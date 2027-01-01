//! Words that a person typed and did not send, and the tmux server they were kept under (#3428). A file in `panel/` of
//! the state folder is named `<server>-<pane number>...`, and the server is its pid, `:` and its start, as tmux says
//! them. A pane's number comes again with the next server, so words whose server is gone are nobody's by their name.
//! They belong to the conversation they were typed for: the pane that runs it takes them back ([`one_of`]). Words
//! with no conversation go to tmux's paste list, where the board and the panel's wrapper put those of a closed pane.

use std::path::{Path, PathBuf};

/// The server this process talks to, as the start of a file's name. None when tmux does not say.
pub fn mark() -> Option<String> {
    let s = crate::data::info::server().ok()?;
    Some(format!("{}:{}", s.pid, s.start))
}

/// A file of `panel/` that a server kept.
pub struct File {
    pub path: PathBuf,
    /// what stands after the server and its `-`: the pane's number, and what the kind adds
    pub rest: String,
}

impl File {
    /// The pane's number, when the file is of the kind that ends in `.kind`.
    pub fn pane(&self, kind: &str) -> Option<&str> {
        let n = self.rest.strip_suffix(kind)?.strip_suffix('.')?;
        (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then_some(n)
    }
}

/// The server at the start of `name`, and the rest.
fn split(name: &str) -> Option<(&str, &str)> {
    let (server, rest) = name.split_once('-')?;
    let pid = server.split_once(':').map_or(server, |(p, _)| p);
    (!pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit())).then_some((server, rest))
}

fn files(dir: &Path) -> impl Iterator<Item = (String, PathBuf)> {
    let all = std::fs::read_dir(dir).into_iter().flatten().flatten();
    all.map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
}

/// Whether the server at the start of a name is gone, for the server `mine`. No clock is compared: a process's start
/// comes from the boot time, which moves when the computer sleeps. With this server's pid it is gone unless it has this
/// server's start. Another pid is gone when /proc has no such process or it is no tmux. What can't be read counts as
/// running, and so does every other server when /proc does not show this one: then it shows another set of processes.
fn gone(server: &str, mine: &str, proc: &Path) -> bool {
    let pid = |s: &str| s.split_once(':').map_or(s, |(p, _)| p).to_string();
    if pid(server) == pid(mine) {
        return server != mine;
    }
    if !proc.join(pid(mine)).is_dir() {
        return false;
    }
    match std::fs::read_to_string(proc.join(pid(server)).join("comm")) {
        Ok(comm) => !comm.starts_with("tmux"),
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

/// The files in `dir` whose server is gone. The caller holds the folder's lock.
pub fn left_over(dir: &Path, mine: &str) -> Vec<File> {
    let proc = crate::data::agents::proc_root();
    let of = |(name, path): (String, PathBuf)| {
        let (server, rest) = split(&name)?;
        gone(server, mine, &proc).then(|| File { path, rest: rest.into() })
    };
    files(dir).filter_map(of).collect()
}

/// The conversation in a claude's line, `<pid>:<start> <pane pid>/<conversation>`, as the board and the panel keep it.
pub fn conversation(claude: &str) -> Option<&str> {
    let (_, id) = claude.rsplit_once('/')?;
    crate::board::is_session_id(id).then_some(id)
}

/// The one of `files` that `of` reads as words for the conversation `id`, with what `of` made of it. None when two
/// are: nothing says which words are meant, so both wait.
pub fn one_of<T>(files: Vec<File>, kind: &str, id: &str, of: impl Fn(&str) -> Option<(String, T)>) -> Option<(PathBuf, T)> {
    let read = |f: File| {
        f.pane(kind)?;
        let (its, t) = of(&std::fs::read_to_string(&f.path).ok()?)?;
        (its == id).then_some((f.path, t))
    };
    let mut all = files.into_iter().filter_map(read);
    let one = all.next()?;
    all.next().is_none().then_some(one)
}

/// The names of before #3428 had the bare pid, with no start. The files that this server wrote under such a name
/// since it started get its name of now, so words typed before an update stay where they are read. It holds for a
/// server that started before [`crate::data::info::OLD_NAME_UNTIL`], and goes on 2027-02-01 with the reader of the
/// old review folder. The caller holds the folder's lock.
pub fn old_name(dir: &Path, mine: &str) {
    let Some((pid, start)) = mine.split_once(':') else { return };
    let Some(start) = start.parse::<u64>().ok().filter(|s| *s < crate::data::info::OLD_NAME_UNTIL) else {
        return;
    };
    let since = |p: &Path| {
        let at = std::fs::metadata(p).and_then(|m| m.modified()).ok()?;
        Some(at.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() >= start)
    };
    for (name, path) in files(dir) {
        let Some(rest) = name.strip_prefix(pid).and_then(|r| r.strip_prefix('-')) else {
            continue;
        };
        let to = dir.join(format!("{mine}-{rest}"));
        if since(&path) == Some(true) && !to.exists() {
            let _ = std::fs::rename(&path, to); // one that stays is left over, and goes by its conversation
        }
    }
}

/// A hidden panel's file with `pane` and its claude `line` written in: the `"pane"` of its state and its line of the
/// claude. The panel refuses a state for another pane, and its send refuses another claude.
fn for_pane(text: &str, pane: &str, line: &str) -> Option<String> {
    let mut parts = text.splitn(4, '\n');
    let (head, state, _, rest) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let mut state: serde_json::Value = serde_json::from_str(state).ok()?;
    *state.as_object_mut()?.get_mut("pane")? = pane.into();
    Some(format!("{head}\n{state}\npane:{line}\n{rest}"))
}

/// The conversation that a hidden panel's file names in its line of the claude, with the file's text.
fn hidden(text: &str) -> Option<(String, String)> {
    let own = text.split('\n').nth(2)?;
    Some((conversation(own.strip_prefix("pane:")?)?.to_string(), text.to_string()))
}

/// `cockpit-tui panel-kept %N`, for scripts/cockpit-panel before it opens on that pane: prints the server's part of
/// the names in `panel/` ([`mark`]), and under it a note for the person or an empty line. Before that, unless
/// COCKPIT_READONLY is set, the files this server kept under a name of before #3428 get their name of now
/// ([`old_name`]), a hidden panel that a server which is gone kept for the pane's conversation becomes the pane's, and
/// the texts of such a server that name no conversation go to tmux's paste list. Exit 0, 3 when tmux did not say
/// which server it is, and 2 for a usage error.
pub fn main(args: &[String]) -> i32 {
    let [pane] = args else {
        crate::out::err_line("usage: cockpit-tui panel-kept %N");
        return 2;
    };
    if !crate::board::is_pane_id(pane) {
        crate::out::err_line("usage: cockpit-tui panel-kept %N");
        return 2;
    }
    let Some(mine) = mark() else {
        crate::out::err_line("cockpit-tui: panel-kept: tmux did not say which server it is");
        return 3;
    };
    let var = |n| std::env::var(n).ok();
    let dir = crate::store::state_root(var("XDG_STATE_HOME").as_deref(), var("HOME").as_deref()).map(|r| r.join("panel"));
    let note = dir.filter(|d| d.is_dir()).and_then(|d| tidy(&d, &mine, pane));
    crate::out::line(&mine);
    crate::out::line(note.as_deref().unwrap_or(""));
    0
}

fn tidy(dir: &Path, mine: &str, pane: &str) -> Option<String> {
    let _lock = crate::board::both::lock(dir, crate::board::both::LOCK_WAIT)?;
    old_name(dir, mine);
    let to = dir.join(format!("{mine}-{}.kept", pane.trim_start_matches('%')));
    if !to.exists()
        && let Ok(Some((pid, named, sess))) = crate::panel::claude_read(pane)
        && let Some(line) = crate::panel::claude_line(&pid, &named, &sess)
        && let Some((from, text)) = one_of(left_over(dir, mine), "kept", &sess, hidden)
        && let Some(text) = for_pane(&text, pane, &line)
        && crate::board::write_own(&to, text.as_bytes()).is_ok()
    {
        let _ = std::fs::remove_file(from); // one that stays waits, and is seen as another's
    }
    let mut note = None;
    for f in left_over(dir, mine) {
        let Ok(text) = std::fs::read_to_string(&f.path) else { continue };
        let words = match (f.pane("kept"), f.rest.ends_with(".unsent")) {
            (Some(_), _) if hidden(&text).is_none() => text.split_once('\0').map_or("", |(_, t)| t),
            (None, true) => &text,
            _ => continue,
        };
        let n = f.rest.split(['-', '.']).next().unwrap_or_default();
        if words.trim().is_empty() || crate::data::tmux_keep(words, n).is_ok() {
            let _ = std::fs::remove_file(&f.path); // else the next open hands over a second copy
            if !words.trim().is_empty() {
                note = Some("cockpit: words from before tmux restarted are in tmux's paste list".to_string());
            }
        }
    }
    note
}
