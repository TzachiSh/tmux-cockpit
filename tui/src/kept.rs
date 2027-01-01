//! Words that a person typed and did not send, and the tmux server they were kept under (#3428). A file in `panel/` of
//! the state folder is named `<server>-<pane number>...`, and the server is its pid, `:` and its start, as tmux says
//! them. A pane's number comes again with the next server, so words whose server is gone are nobody's by their name.
//! They belong to the conversation they were typed for: the pane that runs it takes them back ([`for_conversation`]). Words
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
/// A server on another computer, or in a container with its own processes, that keeps its files in this folder is
/// taken as gone: nothing in a name says where its server ran (docs/panel.md).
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

/// How long words wait for a conversation that does not run, from their last write. Then tmux's paste list gets them.
pub const WAIT: std::time::Duration = std::time::Duration::from_secs(30 * 24 * 60 * 60);

/// Whether the words in `path` have waited [`WAIT`]. A file whose time can't be read has not.
pub fn waited_out(path: &Path) -> bool {
    let at = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    at.and_then(|at| at.elapsed().ok()).is_some_and(|d| d > WAIT)
}

/// The agents that left-over words in `dir` wait for: one name for each conversation that none of `runs` is. `named`
/// reads the conversation and the agent's name from a message's file, and none when the agent has its words. A hidden
/// panel's file has no name, so its agent is called by the last part of its folder. It only reads, under no lock.
pub fn waiting(dir: &Path, mine: &str, runs: &[&str], named: impl Fn(&Path, &str) -> Option<(String, String)>) -> Vec<String> {
    let mut all = std::collections::BTreeMap::new();
    for f in left_over(dir, mine) {
        let Ok(text) = std::fs::read_to_string(&f.path) else { continue };
        if f.pane("message").is_some() {
            if let Some((id, name)) = named(&f.path, &text) {
                all.insert(id, name);
            }
        } else if f.pane("kept").is_some()
            && let Some((id, _)) = hidden(&text)
        {
            let folder = text
                .splitn(4, '\n')
                .nth(3)
                .and_then(|rest| rest.split_once('\0'))
                .map_or("", |(folder, _)| folder);
            let name = Path::new(folder).file_name().map(|n| n.to_string_lossy().into_owned());
            all.entry(id).or_insert(name.unwrap_or_default());
        }
    }
    let mut names: Vec<String> = all
        .into_iter()
        .filter(|(id, _)| !runs.contains(&id.as_str()))
        .map(|(_, name)| name)
        .collect();
    names.sort();
    names.dedup();
    names
}

/// The conversation in a claude's line, `<pid>:<start> <pane pid>/<conversation>`, as the board and the panel keep it.
pub fn conversation(claude: &str) -> Option<&str> {
    let (_, id) = claude.rsplit_once('/')?;
    crate::board::is_session_id(id).then_some(id)
}

/// A file with what a reader made of it.
pub type Read<T> = (PathBuf, T);

/// Those of `files` that `of` reads as words for the conversation `id`, each with what `of` made of it: the one that
/// was written last, and the older ones. The one place that decides between two: the pane that runs the conversation
/// takes the newest, and the caller hands the older ones to tmux's paste list, so none waits out of sight.
pub fn for_conversation<T>(
    files: Vec<File>,
    kind: &str,
    id: &str,
    of: impl Fn(&Path, &str) -> Option<(String, T)>,
) -> Option<(Read<T>, Vec<Read<T>>)> {
    let read = |f: File| {
        f.pane(kind)?;
        let (its, t) = of(&f.path, &std::fs::read_to_string(&f.path).ok()?)?;
        (its == id).then_some((f.path, t))
    };
    let mut all: Vec<_> = files.into_iter().filter_map(read).collect();
    all.sort_by_key(|(path, _)| std::fs::metadata(path).and_then(|m| m.modified()).ok());
    let newest = all.pop()?;
    Some((newest, all))
}

/// The words in the text of a hidden panel's file: what stands after the folder. A file that was cut short has no
/// such part, and a person gets all of it.
fn words(text: &str) -> &str {
    text.split_once('\0').map_or(text, |(_, words)| words)
}

/// A write that was interrupted leaves its temporary file: `new.<random>` of the panel's wrapper, and
/// `<name>.new.<pid>` of [`crate::board::write_own`]. Those that are [`WAIT`] old go, their words to tmux's paste
/// list first. True when tmux took any. The caller holds the folder's lock.
pub fn old_temps(dir: &Path) -> bool {
    let mut took = false;
    for (name, path) in files(dir) {
        let temp = name.starts_with("new.") || name.rsplit_once(".new.").is_some_and(|(_, pid)| pid.parse::<u32>().is_ok());
        if !temp || !waited_out(&path) {
            continue;
        }
        let text = std::fs::read(&path)
            .map(|b| String::from_utf8_lossy(&b).replace('\0', "\n"))
            .unwrap_or_default();
        if text.trim().is_empty() {
            let _ = std::fs::remove_file(&path);
        } else if crate::data::tmux_keep(&text, "0").is_ok() {
            let _ = std::fs::remove_file(&path); // else the next look hands over a second copy
            took = true;
        }
    }
    took
}

/// The names of before #3428 had the bare pid, with no start. The files that this server wrote under such a name
/// since it started get its name of now, so words typed before an update stay where they are read
/// ([`crate::data::info::old_since`], which goes on 2027-02-01). The caller holds the folder's lock.
pub fn old_name(dir: &Path, mine: &str) {
    let Some((pid, Ok(start))) = mine.split_once(':').map(|(p, s)| (p, s.parse::<u64>())) else {
        return;
    };
    for (name, path) in files(dir) {
        let Some(rest) = name.strip_prefix(pid).and_then(|r| r.strip_prefix('-')) else {
            continue;
        };
        let to = dir.join(format!("{mine}-{rest}"));
        if crate::data::info::old_since(&path, start) && !to.exists() {
            let _ = std::fs::rename(&path, to); // one that stays is left over, and goes by its conversation
        }
    }
}

/// Calls `f` with the claude of each `"of"` in a hidden panel's state. An answer, a question left open and a filled
/// template keep the claude they are for there, and not in the file's line of the claude (`of_out` in panel/action.rs).
fn ofs(v: &mut serde_json::Value, f: &mut dyn FnMut(&mut serde_json::Value)) {
    use serde_json::Value;
    match v {
        Value::Object(m) => {
            for (k, v) in m {
                match v.as_array_mut().map(Vec::as_mut_slice) {
                    Some([_, _, claude]) if k == "of" => f(claude),
                    _ => ofs(v, f),
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|v| ofs(v, f)),
        _ => {}
    }
}

/// A hidden panel's file with `pane` written into its state, and its claude `line` wherever the file names the
/// conversation of that line. The panel refuses a state for another pane, and a send refuses another claude.
fn for_pane(text: &str, pane: &str, line: &str) -> Option<String> {
    let mut parts = text.splitn(4, '\n');
    let (head, state, own, rest) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let same = |claude: &str| conversation(claude).is_some() && conversation(claude) == conversation(line);
    let mut state: serde_json::Value = serde_json::from_str(state).ok()?;
    *state.as_object_mut()?.get_mut("pane")? = pane.into();
    ofs(&mut state, &mut |claude| {
        if claude.as_str().is_some_and(same) {
            *claude = line.into();
        }
    });
    let own = match own.strip_prefix("pane:") {
        Some(claude) if same(claude) => format!("pane:{line}"),
        _ => own.to_string(),
    };
    Some(format!("{head}\n{state}\n{own}\n{rest}"))
}

/// The conversation that a hidden panel's file names, in its line of the claude or else in its state, with the
/// file's text.
fn hidden(text: &str) -> Option<(String, String)> {
    let mut lines = text.split('\n');
    let (state, own) = (lines.nth(1)?, lines.next()?);
    let mut id = own.strip_prefix("pane:").and_then(conversation).map(str::to_string);
    if id.is_none()
        && let Ok(mut state) = serde_json::from_str(state)
    {
        ofs(&mut state, &mut |claude| {
            id = id.take().or_else(|| conversation(claude.as_str()?).map(str::to_string));
        });
    }
    Some((id?, text.to_string()))
}

/// `cockpit-tui panel-kept %N`, for scripts/cockpit-panel before it opens on that pane: prints the server's part of
/// the names in `panel/` ([`mark`]), and under it a note for the person or an empty line. Before that, unless
/// COCKPIT_READONLY is set, the files this server kept under a name of before #3428 get their name of now
/// ([`old_name`]), a hidden panel that a server which is gone kept for the pane's conversation becomes the pane's, and
/// the texts of such a server that name no conversation, or that waited [`WAIT`] for theirs, go to tmux's paste list. Exit 0, 3 when tmux did not say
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

/// What the panel's wrapper says when words went to the paste list.
const PASTED: &str = "cockpit: words from before tmux restarted are in tmux's paste list";

fn tidy(dir: &Path, mine: &str, pane: &str) -> Option<String> {
    let _lock = crate::board::both::lock(dir, crate::board::both::LOCK_WAIT)?;
    old_name(dir, mine);
    let to = dir.join(format!("{mine}-{}.kept", pane.trim_start_matches('%')));
    let mut note = None;
    if !to.exists()
        && let Ok(Some((pid, named, sess))) = crate::panel::claude_read(pane)
        && let Some(line) = crate::panel::claude_line(&pid, &named, &sess)
        && let Some(((from, text), older)) = for_conversation(left_over(dir, mine), "kept", &sess, |_, text| hidden(text))
        && let Some(text) = for_pane(&text, pane, &line)
        && crate::board::write_own(&to, text.as_bytes()).is_ok()
    {
        let _ = std::fs::remove_file(from); // one that stays waits, and is seen as another's
        for (path, text) in older {
            if words(&text).trim().is_empty() || crate::data::tmux_keep(words(&text), pane).is_ok() {
                let _ = std::fs::remove_file(path); // else the next open hands over a second copy
                note = Some(PASTED.to_string());
            }
        }
    }
    if old_temps(dir) {
        note = Some(PASTED.to_string());
    }
    for f in left_over(dir, mine) {
        if f.pane("kept").is_none() && !f.rest.ends_with(".unsent") {
            continue;
        }
        let text = match std::fs::read_to_string(&f.path) {
            Ok(text) => text,
            Err(e) => {
                let name = f.path.display();
                crate::data::log(&format!(
                    "cockpit-tui: panel-kept: {name} of before a restart can't be read, it stays: {e}"
                ));
                continue;
            }
        };
        let words = match f.pane("kept") {
            Some(_) if hidden(&text).is_some() && !waited_out(&f.path) => continue,
            Some(_) => words(&text),
            None => &text,
        };
        let n = f.rest.split(['-', '.']).next().unwrap_or_default();
        if words.trim().is_empty() || crate::data::tmux_keep(words, n).is_ok() {
            let _ = std::fs::remove_file(&f.path); // else the next open hands over a second copy
            if !words.trim().is_empty() {
                note = Some(PASTED.to_string());
            }
        }
    }
    note
}
