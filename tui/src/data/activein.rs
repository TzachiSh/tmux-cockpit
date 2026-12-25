//! #462: the trees a session's own tool calls reached. Claude Code keeps a session's cwd
//! where it launched, so a `cd X && ...` in one Bash call moves neither the hooks' cwd nor
//! the transcript's. The fold ([`super::fold`]) hands each main-thread tool call to
//! [`dir_of`], which reads the folder it names without touching the disk; [`recent`] turns
//! those folders into git toplevels with their ages, for `workdir::Candidates::active`.
//! No git fork: a toplevel is found by walking up to a `.git`, and kept for [`TTL`].
use super::workdir::Recent;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// How many distinct folders one transcript's fold keeps, the newest of each.
pub(super) const KEEP: usize = 8;
/// How long a walk's answer, a tree or none, is kept.
const TTL: Duration = Duration::from_secs(10);
/// Past this many folders the memory drops what is past its [`TTL`], then all of it.
const CACHE_MAX: usize = 256;
/// A command is read this far; the folder a call works in is named up front.
const SCAN_MAX: usize = 16 * 1024;
/// A longer word is no path.
const WORD_MAX: usize = 4096;

/// The folder a tool call works in, absolute and normalised, or None. Bash: the first
/// command of the call that is a `cd`, a `pushd` or a `git -C`. Edit, MultiEdit, Write,
/// Read: the folder of `file_path`; NotebookEdit: of `notebook_path`. A relative path is
/// read against the row's `cwd`; `~` and a leading `$HOME` against `home`.
pub(super) fn dir_of(name: &str, input: &Value, cwd: &str, home: &str) -> Option<String> {
    let path = |k: &str| input[k].as_str().filter(|p| !p.is_empty());
    match name {
        "Bash" => bash_dir(path("command")?, cwd, home),
        "Edit" | "MultiEdit" | "Write" | "Read" => parent(&resolve(path("file_path")?, cwd)?),
        "NotebookEdit" => parent(&resolve(path("notebook_path")?, cwd)?),
        _ => None,
    }
}

/// `p` absolute: as it is when it starts with `/`, else under `cwd`, which must be.
fn resolve(p: &str, cwd: &str) -> Option<String> {
    match (p.starts_with('/'), cwd.starts_with('/')) {
        (true, _) => normal(p),
        (false, true) => normal(&format!("{cwd}/{p}")),
        _ => None,
    }
}

/// `.` and `..` resolved as text, as bash's logical `cd` does; repeated slashes dropped.
fn normal(p: &str) -> Option<String> {
    let mut parts: Vec<&str> = vec![];
    for c in p.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            c => parts.push(c),
        }
    }
    Some(format!("/{}", parts.join("/")))
}

fn parent(p: &str) -> Option<String> {
    let (dir, _) = p.rsplit_once('/').filter(|(_, f)| !f.is_empty())?;
    Some(if dir.is_empty() { "/".into() } else { dir.into() })
}

/// One shell word, or `None` for a word whose value needs the shell (a `$`, a glob, a
/// command substitution), and the separators between commands.
#[derive(Debug, PartialEq)]
enum Tok {
    Word(Option<String>),
    Sep,
}

/// The command's words and separators, up to a heredoc (its body is no command) or
/// [`SCAN_MAX`]. Quotes, backslashes, `~` and a leading `$HOME` are the shell's.
fn lex(cmd: &str, home: &str) -> Vec<Tok> {
    let end = cmd.char_indices().nth(SCAN_MAX).map_or(cmd.len(), |(i, _)| i);
    let mut cs = cmd[..end].chars().peekable();
    let (mut out, mut w, mut bad, mut open) = (vec![], String::new(), false, false);
    let flush = |out: &mut Vec<Tok>, w: &mut String, bad: &mut bool, open: &mut bool| {
        if *open {
            let ok = !*bad && w.len() <= WORD_MAX;
            out.push(Tok::Word(ok.then(|| std::mem::take(w))));
        }
        (*bad, *open) = (false, false);
        w.clear();
    };
    // `$HOME` or `${HOME}` at the word's start, and nothing of a longer name after it
    let home_at = |cs: &mut std::iter::Peekable<std::str::Chars>, w: &str| {
        let rest: String = cs.clone().take(7).collect();
        let n = [("{HOME}", 6), ("HOME", 4)].into_iter().find(|(s, _)| rest.starts_with(s))?.1;
        let next = rest.chars().nth(n);
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        (w.is_empty() && !home.is_empty() && (n == 6 || !next.is_some_and(word))).then(|| {
            cs.nth(n - 1);
        })
    };
    while let Some(c) = cs.next() {
        match c {
            ' ' | '\t' => flush(&mut out, &mut w, &mut bad, &mut open),
            '\n' | ';' | '&' | '|' | '(' | ')' | '<' | '>' => {
                flush(&mut out, &mut w, &mut bad, &mut open);
                if c == '<' && cs.peek() == Some(&'<') {
                    return out;
                }
                out.push(Tok::Sep);
            }
            '#' if !open => while cs.next_if(|&c| c != '\n').is_some() {},
            '\'' => {
                open = true;
                loop {
                    match cs.next() {
                        Some('\'') => break,
                        Some(c) => w.push(c),
                        None => return out,
                    }
                }
            }
            '"' => {
                open = true;
                loop {
                    match cs.next() {
                        Some('"') => break,
                        Some('\\') => match cs.next() {
                            Some(e @ ('$' | '`' | '"' | '\\')) => w.push(e),
                            Some('\n') => {}
                            Some(e) => w.extend(['\\', e]),
                            None => return out,
                        },
                        Some('$') => match home_at(&mut cs, &w) {
                            Some(()) => w.push_str(home),
                            None => bad = true,
                        },
                        Some('`') => bad = true,
                        Some(c) => w.push(c),
                        None => return out,
                    }
                }
            }
            '\\' => match cs.next() {
                Some('\n') => {}
                Some(e) => {
                    open = true;
                    w.push(e);
                }
                None => {}
            },
            '$' => {
                match home_at(&mut cs, &w) {
                    Some(()) => w.push_str(home),
                    None => bad = true,
                }
                open = true;
            }
            '~' if !open => {
                open = true;
                match cs.peek() {
                    None | Some('/' | ' ' | '\t' | '\n' | ';' | '&' | '|' | ')') if !home.is_empty() => w.push_str(home),
                    _ => bad = true,
                }
            }
            '`' | '*' | '?' | '[' | '{' => (open, bad) = (true, true),
            c => {
                open = true;
                w.push(c);
            }
        }
    }
    flush(&mut out, &mut w, &mut bad, &mut open);
    out
}

/// The first command of `cmd` that names a folder: `cd`/`pushd` and its argument, or `git`
/// with `-C`. One whose folder needs the shell (`cd "$X"`) ends the read: the rest of the
/// call ran somewhere this cannot name.
fn bash_dir(cmd: &str, cwd: &str, home: &str) -> Option<String> {
    let toks = lex(cmd, home);
    for seg in toks.split(|t| *t == Tok::Sep) {
        let words: Vec<Option<&str>> = seg
            .iter()
            .map(|t| match t {
                Tok::Word(w) => w.as_deref(),
                Tok::Sep => None,
            })
            .collect();
        match words.first() {
            Some(Some("cd" | "pushd")) => {
                let arg = words[1..].iter().find(|w| !w.is_some_and(|w| w.starts_with('-') && w.len() > 1));
                let arg = (*arg?)?;
                return (arg != "-" && !arg.starts_with('+')).then(|| resolve(arg, cwd)).flatten();
            }
            Some(Some("git")) => {
                let (mut at, mut i) = (None::<String>, 1);
                while let Some(w) = words.get(i) {
                    match *w {
                        Some("-C") => {
                            let p = (*words.get(i + 1)?)?;
                            at = Some(resolve(p, at.as_deref().unwrap_or(cwd))?);
                            i += 2;
                        }
                        Some("-c") => i += 2,
                        Some(o) if o.starts_with('-') => i += 1,
                        _ => break,
                    }
                }
                if at.is_some() {
                    return at;
                }
            }
            _ => {}
        }
    }
    None
}

/// The longest `.git` file read: one `gitdir:` line.
const DOTGIT_MAX: u64 = 4096;

/// What `dotgit` says of its folder, as git's discovery reads it (setup.c,
/// setup_git_directory_gently_1): None when there is no `.git` there, or a `.git` directory
/// with no `HEAD`, so the walk goes on up; else the folder's git dir, a `.git` directory or
/// the directory a `.git` file's `gitdir:` names (a linked worktree, a submodule), read
/// relative to the file's folder, a CR at its end dropped. A `.git` file that cannot be read or
/// names no directory is `Some(None)`: the walk stops there, as git's does.
fn git_dir(dotgit: &Path) -> Option<Option<PathBuf>> {
    if dotgit.metadata().ok()?.is_dir() {
        return dotgit.join("HEAD").is_file().then(|| Some(dotgit.to_path_buf()));
    }
    Some(gitfile(dotgit))
}

/// The directory a `.git` file's first line, `gitdir: <path>`, names, read relative to the
/// file's folder, or None. The line ends at its LF or CRLF, as `lines` cuts it, so a CR is no
/// part of the path, and only the blank after `gitdir:` is dropped.
fn gitfile(dotgit: &Path) -> Option<PathBuf> {
    let s = small_file(dotgit)?;
    let g = s.lines().next()?.strip_prefix("gitdir:")?;
    Some(dotgit.parent()?.join(g.trim_start())).filter(|d| d.is_dir())
}

/// `p` when it is a regular file of at most [`DOTGIT_MAX`] bytes, symlinks followed, read
/// no further than that (#1358 review): the agent owns the tree, and a FIFO there blocks a
/// plain open, a link to /dev/zero is an endless read. The open never waits, and the file
/// it opened is the one checked, so a swap after a check cannot slip one in.
fn small_file(p: &Path) -> Option<String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(p).ok()?;
    let md = f.metadata().ok()?;
    if !md.is_file() || md.len() > DOTGIT_MAX {
        return None;
    }
    let mut s = String::new();
    f.take(DOTGIT_MAX).read_to_string(&mut s).ok()?;
    Some(s)
}

/// The git toplevel holding `dir`, symlinks resolved, found by walking up to a `.git`, and the
/// git dir that `.git` names ([`git_dir`]), as it names it (#2467). `dir` itself need not
/// exist (a removed subfolder of a tree that still does). A relative `dir` has none, and so does
/// one whose walk meets a `.git` file that names no repo.
pub(crate) fn repo_at(dir: &str) -> Option<(String, PathBuf)> {
    let mut p = Path::new(dir);
    if !p.is_absolute() {
        return None;
    }
    #[cfg(test)]
    WALKS.with(|n| n.set(n.get() + 1));
    loop {
        if let Some(found) = git_dir(&p.join(".git")) {
            let g = found?;
            return std::fs::canonicalize(p).ok().map(|p| (p.display().to_string(), g));
        }
        p = p.parent()?;
    }
}

/// [`repo_at`]'s toplevel alone.
fn toplevel(dir: &str) -> Option<String> {
    repo_at(dir).map(|(top, _)| top)
}

thread_local! {
    /// [`toplevel`]'s answers by folder, each with when it was found.
    static TOPS: RefCell<HashMap<String, (Instant, Option<String>)>> = RefCell::new(HashMap::new());
    #[cfg(test)]
    static WALKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// [`toplevel`] through the memory, at `now`: an answer younger than [`TTL`] stands.
fn top_at(dir: &str, now: Instant) -> Option<String> {
    let kept = TOPS.with(|c| c.borrow().get(dir).cloned());
    if let Some((_, t)) = kept.filter(|(at, _)| now.saturating_duration_since(*at) < TTL) {
        return t;
    }
    let t = toplevel(dir);
    TOPS.with(|c| {
        let mut c = c.borrow_mut();
        c.insert(dir.to_string(), (now, t.clone()));
        if c.len() > CACHE_MAX {
            c.retain(|_, (at, _)| now.saturating_duration_since(*at) < TTL);
        }
        if c.len() > CACHE_MAX {
            c.clear();
        }
    });
    t
}

/// The folders the fold saw, as the git trees holding them and the seconds since the
/// newest call in each, newest first. A folder in no tree is left out.
pub(super) fn recent(seen: &[(String, SystemTime)], now: SystemTime) -> Vec<Recent> {
    recent_at(seen, now, Instant::now())
}

fn recent_at(seen: &[(String, SystemTime)], now: SystemTime, clock: Instant) -> Vec<Recent> {
    let mut out: Vec<Recent> = vec![];
    for (dir, at) in seen {
        let Some(top) = top_at(dir, clock) else { continue };
        // a stamp from the future is now
        let age = now.duration_since(*at).map_or(0, |d| d.as_secs());
        match out.iter_mut().find(|r| r.dir == top) {
            Some(r) => r.age = r.age.min(age),
            None => out.push(Recent { dir: top, age }),
        }
    }
    out.sort_by_key(|r| r.age);
    out
}
