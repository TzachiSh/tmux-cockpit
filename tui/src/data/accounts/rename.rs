//! The steps of an account's rename, each undone or finished from a note. The note is on disk before the first step, with
//! what each one changes, so that a rename that a fault or a stopped computer cut off leaves no half: it is
//! finished when every step was done, and else taken back ([`Note::settle`]).
use serde::{Deserialize, Serialize};
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// The note's name in cockpit's state folder.
const NOTE: &str = "rename.json";

/// Held beside it while a rename is at work, so that one that was cut off can be told from it.
pub(crate) const LOCK: &str = "rename.lock";

/// Where tmux keeps a value that names the account or its folder.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Place {
    /// A global option.
    Global(String),
    /// A pane's option.
    Pane(String, String),
    /// `CLAUDE_CONFIG_DIR` for new panes, of one session or of the server.
    Env(Option<String>),
}

/// How a text names the account.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Kind {
    /// By whole paths that are its folder or lie under it.
    Paths,
    /// Claude Code's own stand-in for `rm`.
    Guard,
    /// The pool, names with blanks between them.
    Pool,
    /// The pool in cockpit's settings file.
    Settings,
    /// The pool in the mark of what the settings file has set.
    Mark,
}

/// One change. It holds no text of what it changes, as that can hold a token or an email: each way is made from the two names
/// ([`Note::turned`]), so a step can be taken again and taken back whatever was done before.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Step {
    /// The account's folder. `id` is its inode ([`id`]), as another folder can have either name by now.
    Folder {
        from: PathBuf,
        to: PathBuf,
        id: u64,
    },
    /// A file of cockpit's own.
    Move {
        from: PathBuf,
        to: PathBuf,
    },
    Text {
        file: PathBuf,
        kind: Kind,
    },
    /// A link whose target is in the folder.
    Link {
        at: PathBuf,
    },
    Tmux {
        place: Place,
        kind: Kind,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Note {
    pub(crate) old: String,
    pub(crate) new: String,
    /// The folder before and after, in each way its full path is spelled.
    pub(crate) spelled: Vec<(String, String)>,
    /// The tmux server that the steps are about, by [`proc_mark`](crate::data::agents::proc_mark).
    pub(crate) server: String,
    pub(crate) steps: Vec<Step>,
    /// Files of an account that had the new name once and is gone. They are deleted once the rename is done.
    pub(crate) leftovers: Vec<PathBuf>,
}

/// The account's folder, as it is now.
pub(crate) struct Own<'a> {
    at: &'a Path,
    /// The folder that has the other of the two names. It was made since.
    other: Option<&'a Path>,
    moved: bool,
}

impl Own<'_> {
    /// Whether it has its new name while another folder has the old one, so that it can't go back.
    pub(crate) fn taken(&self) -> bool {
        self.moved && self.other.is_some()
    }
}

/// Why nobody can say where the account's folder is.
pub(crate) struct Lost {
    why: String,
    /// Whether both names could be looked at, so that another look says the same.
    sure: bool,
}

impl From<Lost> for String {
    fn from(l: Lost) -> String {
        l.why
    }
}

/// How a rename that was cut off ended.
pub(crate) enum End {
    Done,
    /// Done too, as it could not go back: another folder has the old name.
    Forward,
    Back,
}

/// How tmux is read and written, so that the steps can be tried without one.
pub(crate) trait Tmux {
    fn get(&self, place: &Place) -> Result<String, String>;
    fn set(&self, place: &Place, value: &str) -> Result<(), String>;
    /// Which server this is, by its pid and start. Err when it gives no answer, as that is no sign that it has ended.
    fn server(&self) -> Result<String, String>;
}

fn short(p: &Path) -> String {
    crate::store::home_path(&crate::store::shown(p))
}

fn said(at: &Path, e: std::io::Error) -> String {
    let why = match e.raw_os_error() {
        Some(libc::ENOSPC | libc::EDQUOT) => "the disk is full".into(),
        Some(libc::EACCES | libc::EPERM | libc::EROFS) => "you have no right to write there".into(),
        _ => e.to_string(),
    };
    format!("{} cannot be changed: {why}", short(at))
}

/// Moves `from` to `to`, and never onto something that is there.
fn shift(from: &Path, to: &Path) -> Result<(), String> {
    let c = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(|_| format!("{} holds a zero byte", p.display()));
    let (a, b) = (c(from)?, c(to)?);
    // The call by its number, as musl has no function for it.
    // SAFETY: two strings that end in a zero byte and outlive the call.
    let r = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if r != 0 {
        let e = std::io::Error::last_os_error();
        // never a plain rename in its place: that one can replace what is there
        return Err(match e.raw_os_error() {
            Some(libc::ENOSYS | libc::EINVAL) => format!(
                "{} can't be moved safely: this system has no move that never replaces another folder",
                short(from)
            ),
            Some(libc::EEXIST) => format!("{} is there already", short(to)),
            _ => said(from, e),
        });
    }
    for d in [from.parent(), to.parent()].into_iter().flatten() {
        let _ = std::fs::File::open(d).and_then(|d| d.sync_all());
    }
    Ok(())
}

fn beside(file: &Path) -> PathBuf {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    file.with_file_name(format!(".{name}.cockpit-rename"))
}

/// `text` as the whole of `file`, with the mode that it has.
fn rewrite(file: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    let tmp = beside(file);
    let write = || {
        let mode = std::fs::metadata(file)?.mode() & 0o7777;
        let _ = std::fs::remove_file(&tmp);
        let mut f = std::fs::File::options().write(true).create_new(true).mode(0o600).open(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.set_permissions(std::fs::Permissions::from_mode(mode))?;
        f.sync_all()?;
        std::fs::rename(&tmp, file)?;
        file.parent().map_or(Ok(()), |d| std::fs::File::open(d)?.sync_all())
    };
    write().map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        said(file, e)
    })
}

/// The inode of what has the name `p`, a link not followed, None when nothing has it. Its device says no more here, as both
/// names are in the home folder, and the system can give that another number after a restart.
pub(crate) fn id(p: &Path) -> Result<Option<u64>, String> {
    match p.symlink_metadata() {
        Ok(m) => Ok(Some(m.ino())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{} cannot be read: {e}", short(p))),
    }
}

/// Why no claude starts in `dir` now. Every start of cockpit's asks it, as a claude would make the folder that is being renamed
/// again. A rename that was cut off stops only a start in a folder that is not there, so an account never stays shut.
pub(crate) fn under_way(root: &Path, dir: &Path) -> Option<String> {
    let note = match Note::read(root) {
        Ok(None) => return None,
        Ok(Some(n)) if !n.about(dir) => return None,
        n => n.map(Option::unwrap_or_default),
    };
    let running = std::fs::File::open(root.join(LOCK)).is_ok_and(|f| {
        crate::store::hold(f, libc::LOCK_SH, std::time::Duration::ZERO).is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
    });
    match note {
        _ if !running && dir.exists() => None,
        Err(why) => Some(why),
        Ok(n) if running => Some(format!("account {} is being renamed, try again in a moment", n.old)),
        Ok(n) => Some(format!(
            "a rename of account {} to {} was cut off. Open the accounts to end it",
            n.old, n.new
        )),
    }
}

impl Note {
    /// The note under `root`, cockpit's state folder, none when no rename is under way.
    pub(crate) fn read(root: &Path) -> Result<Option<Note>, String> {
        let at = root.join(NOTE);
        match std::fs::read(&at) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{} cannot be read: {e}", crate::store::shown(&at))),
            Ok(t) => serde_json::from_slice(&t)
                .map(Some)
                .map_err(|e| format!("{} is no note of a rename: {e}", crate::store::shown(&at))),
        }
    }

    fn write(&self, root: &Path) -> Result<(), String> {
        let at = root.join(NOTE);
        let text = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        crate::store::replace_file(root, &beside(&at), &at, &text).map_err(|(p, e)| said(&p, e))
    }

    /// Whether `dir` is the folder, before or after.
    fn about(&self, dir: &Path) -> bool {
        self.spelled.iter().any(|(old, new)| dir == Path::new(old) || dir == Path::new(new))
    }

    /// `text` with the new name in place of the old one, or with `back` the old one in place of the new. None when nothing in
    /// it changes.
    pub(crate) fn turned(&self, kind: Kind, text: &str, back: bool) -> Option<String> {
        let way = |old: &str, new: &str| match back {
            true => (new.to_string(), old.to_string()),
            false => (old.to_string(), new.to_string()),
        };
        let (from, to) = way(&self.old, &self.new);
        let all = |pairs: Vec<(String, String)>, by: fn(&str, &str, &str) -> Option<String>| {
            pairs.iter().fold(None, |t: Option<String>, (from, to)| {
                by(t.as_deref().unwrap_or(text), from, to).or(t)
            })
        };
        let full = || self.spelled.iter().map(|(old, new)| way(old, new));
        match kind {
            Kind::Paths => {
                let quoted = |p: &String| serde_json::to_string(p).map_or(p.clone(), |q| q[1..q.len() - 1].to_string());
                let json = full().map(|(a, b)| (quoted(&a), quoted(&b))).filter(|p| !full().any(|f| f == *p));
                let home = ["~", "$HOME", "${HOME}"].map(|h| (format!("{h}/.claude-{from}"), format!("{h}/.claude-{to}")));
                all(full().chain(json).chain(home).collect(), moved_paths)
            }
            Kind::Guard => all(full().collect(), moved_guard),
            Kind::Pool => moved_name(text, &from, &to),
            Kind::Settings => crate::settings::saved::moved_pool(text, &from, &to),
            Kind::Mark => crate::settings::saved::moved_mark(text, &from, &to),
        }
    }

    /// The account's folder, by whichever name it has now. Err when neither has it or nobody can tell, and no rename ends then.
    pub(crate) fn folder(&self) -> Result<Own<'_>, Lost> {
        let lost = |why: String| Lost { why, sure: true };
        let look = |p: &Path| id(p).map_err(|why| Lost { why, sure: false });
        let own = self.steps.iter().find_map(|s| match s {
            Step::Folder { from, to, id } => Some((from, to, *id)),
            _ => None,
        });
        let (from, to, own) = own.ok_or_else(|| lost("its note names no folder".into()))?;
        let (old, new) = (look(from)?, look(to)?);
        match (old == Some(own), new == Some(own)) {
            (true, false) => Ok(Own {
                at: from,
                other: new.map(|_| to.as_path()),
                moved: false,
            }),
            (false, true) => Ok(Own {
                at: to,
                other: old.map(|_| from.as_path()),
                moved: true,
            }),
            _ => Err(lost(match (old, new) {
                (None, None) => format!("neither {} nor {} is there", short(from), short(to)),
                (Some(_), Some(_)) => format!("cockpit can't tell if {} or {} is the account's folder", short(from), short(to)),
                (Some(_), None) => format!("cockpit can't tell if {} is the account's folder", short(from)),
                (None, Some(_)) => format!("cockpit can't tell if {} is the account's folder", short(to)),
            })),
        }
    }

    /// What `step` has to change now to go its way, or `back`. None when there is nothing, as it is done, or its place is gone.
    fn change(&self, step: &Step, tmux: Option<&dyn Tmux>, back: bool) -> Result<Option<String>, String> {
        let gone = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
        let own = self.folder()?;
        Ok(match step {
            Step::Folder { .. } => (own.moved == back).then(String::new),
            Step::Move { from, to } => {
                let (from, to) = if back { (to, from) } else { (from, to) };
                (id(from)?.is_some() && id(to)?.is_none()).then(String::new)
            }
            // before the folder moved, one that is there by the new name is another one
            Step::Text { file: at, .. } | Step::Link { at } if !own.moved && own.other.is_some_and(|o| at.starts_with(o)) => None,
            Step::Text { file, kind } => match std::fs::read_to_string(file) {
                Ok(t) => self.turned(*kind, &t, back),
                Err(e) if gone(&e) => None,
                Err(e) => return Err(said(file, e)),
            },
            Step::Link { at } => match std::fs::read_link(at) {
                Ok(t) => t.to_str().and_then(|t| self.turned(Kind::Paths, t, back)),
                Err(e) if gone(&e) => None,
                Err(e) => return Err(said(at, e)),
            },
            Step::Tmux { place, kind } => match tmux {
                Some(t) => self.turned(*kind, &t.get(place)?, back),
                None => None,
            },
        })
    }

    fn take(&self, step: &Step, tmux: Option<&dyn Tmux>, back: bool) -> Result<(), String> {
        if let Step::Text { file: at, .. } | Step::Link { at } = step {
            // what a cut left of this step, while it can be found by this path
            let _ = std::fs::remove_file(beside(at));
        }
        let Some(now) = self.change(step, tmux, back)? else {
            return Ok(());
        };
        match (step, tmux) {
            (Step::Folder { from, to, .. } | Step::Move { from, to }, _) if back => shift(to, from),
            (Step::Folder { from, to, .. } | Step::Move { from, to }, _) => shift(from, to),
            (Step::Text { file, .. }, _) => rewrite(file, &now),
            (Step::Link { at }, _) => {
                let tmp = beside(at);
                let put = std::os::unix::fs::symlink(&now, &tmp).and_then(|()| std::fs::rename(&tmp, at));
                put.map_err(|e| said(at, e))
            }
            (Step::Tmux { place, .. }, Some(t)) => t.set(place, &now),
            (Step::Tmux { .. }, None) => Ok(()),
        }
    }

    /// Deletes the note, so the rename is over.
    fn close(&self, root: &Path) -> Result<(), String> {
        let at = root.join(NOTE);
        std::fs::remove_file(&at).map_err(|e| said(&at, e))?;
        let _ = std::fs::File::open(root).and_then(|d| d.sync_all());
        Ok(())
    }

    /// Ends the rename from wherever it is: done when every step is, else back. Where another folder has the old name it can't go
    /// back, so the rest is done.
    fn end(&self, root: &Path, tmux: &dyn Tmux) -> Result<End, String> {
        // one that ended took its values with it, and another was started since with what the files say
        let tmux = match tmux.server()? {
            now if now == self.server => Some(tmux),
            _ if crate::data::agents::ended(&self.server) => None,
            _ => return Err("it was begun in another tmux server that still runs. Open the accounts there, or end that server".into()),
        };
        let mut left = false;
        for s in &self.steps {
            left |= self.change(s, tmux, false)?.is_some();
        }
        let end = match (left, self.folder()?.taken()) {
            (false, _) => End::Done,
            (true, true) => End::Forward,
            (true, false) => End::Back,
        };
        if let End::Back = end {
            self.steps.iter().rev().try_for_each(|s| self.take(s, tmux, true))?;
        } else {
            self.steps.iter().try_for_each(|s| self.take(s, tmux, false))?;
        }
        self.close(root)?;
        if !matches!(end, End::Back) {
            for f in &self.leftovers {
                let _ = std::fs::remove_file(f);
            }
        }
        Ok(end)
    }

    /// Writes the note, takes every step, and deletes the note. `held` is asked between the note and the first step, as the
    /// note is what keeps cockpit's own starts off the folder. A step that fails takes the others back.
    pub(crate) fn run(&self, root: &Path, tmux: &dyn Tmux, held: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        self.write(root)?;
        let went = held().and_then(|()| self.steps.iter().try_for_each(|s| self.take(s, Some(tmux), false)));
        match (self.end(root, tmux), went) {
            (Ok(End::Back), Err(why)) => Err(format!("Everything is as before: {why}")),
            (Ok(End::Back), Ok(())) => Err("Everything is as before: something was changed back meanwhile".into()),
            (Ok(End::Done | End::Forward), _) => Ok(()),
            (Err(why), _) => Err(self.stuck(root, &why)),
        }
    }

    /// Ends a rename that was cut off.
    pub(crate) fn settle(&self, root: &Path, tmux: &dyn Tmux) -> Result<End, String> {
        self.end(root, tmux).map_err(|why| self.stuck(root, &why))
    }

    /// What to say of a rename that can go neither way now.
    fn stuck(&self, root: &Path, why: &str) -> String {
        let head = format!("The rename of account {} to {} isn't finished", self.old, self.new);
        match self.folder() {
            Ok(own) => {
                let other = own
                    .other
                    .map_or(String::new(), |o| format!(" {} is a new folder that was made since.", short(o)));
                format!(
                    "{head}: {why}. The account with its login and conversations is in {}, and you can start it.{other} \
                     Put right what stopped it, then open the accounts again",
                    short(own.at)
                )
            }
            Err(Lost { why, sure: false }) => format!("{head}: {why}. Put right what stopped it, then open the accounts again"),
            Err(Lost { why, .. }) => format!(
                "{head}: {why}. Bring the folder back as it was, then open the accounts again. To leave everything as it is now, \
                 delete {}, but the names that cockpit keeps, as for the token and the saved layouts, can then differ from the folder's",
                short(&root.join(NOTE))
            ),
        }
    }
}

/// `names` with the name `to` in place of `from`, and no other byte changed. None when it is not there.
pub(crate) fn moved_name(names: &str, from: &str, to: &str) -> Option<String> {
    let all: String = names
        .split_inclusive(char::is_whitespace)
        .map(|w| match w.trim_end() {
            n if n == from => w.replacen(from, to, 1),
            _ => w.to_string(),
        })
        .collect();
    (all != names).then_some(all)
}

/// `text` with each path that is the folder `old` or lies under it now at `new`, and no other byte changed. None when none is.
/// A path that only starts or ends so is another one: `/mnt/home/me/.claude-2`, `/home/me/.claude-20`.
fn moved_paths(text: &str, old: &str, new: &str) -> Option<String> {
    let part = |c: char| c.is_alphanumeric() || "_-.~$".contains(c);
    let starts = |head: &str| {
        // one more `/` is there in the rule of a permission, `Read(//home/me)`
        let head = head.strip_suffix('/').unwrap_or(head);
        let Some(c) = head.chars().last() else { return true };
        let before = &head[..head.len() - c.len_utf8()];
        // the letter of a line's end in JSON, and the `/` of `file://`, are no part of a path
        let end = "nrt".contains(c) && (before.len() - before.trim_end_matches('\\').len()) % 2 == 1;
        end || c == '/' && before.ends_with(':') || !part(c) && !"/}".contains(c)
    };
    let ends = |tail: &str| !tail.starts_with(part);
    let (mut out, mut rest, mut any) = (String::with_capacity(text.len()), 0, false);
    for (i, _) in text.match_indices(old) {
        let end = i + old.len();
        let ours = starts(&text[..i]) && ends(&text[end..]);
        any |= ours;
        out.push_str(&text[rest..i]);
        out.push_str(if ours { new } else { old });
        rest = end;
    }
    out.push_str(&text[rest..]);
    any.then_some(out)
}

/// `script`, Claude Code's own stand-in for `rm` in the folder `old`, with its one line that holds the folder's `rm-guard`
/// now at `new`. None when it is not as we know it: the path on another line, or on more than one.
fn moved_guard(script: &str, old: &str, new: &str) -> Option<String> {
    let guard = format!("{old}/rm-guard");
    let mut holds = script.lines().filter(|l| l.contains(old));
    let line = holds.next().filter(|l| l.matches(old).count() == 1 && l.contains(&guard))?;
    holds
        .next()
        .is_none()
        .then(|| script.replacen(line, &line.replacen(old, new, 1), 1))
}
