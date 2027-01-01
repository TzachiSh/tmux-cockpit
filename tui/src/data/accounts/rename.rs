//! The steps of an account's rename, each undone or finished from a note. The note is on disk before the first step, with
//! what each one changes and the value before, so that a rename that a fault or a stopped computer cut off leaves no half: it is
//! finished when every step was done, and else taken back ([`Note::settle`]).
use serde::{Deserialize, Serialize};
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// The note's name in cockpit's state folder.
const NOTE: &str = "rename.json";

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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Step {
    Move { from: PathBuf, to: PathBuf },
    Text { file: PathBuf, was: String, now: String },
    Tmux { place: Place, was: String, now: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Note {
    pub(crate) old: String,
    pub(crate) new: String,
    /// The tmux server that the steps are about. Another one was started since with what the files say.
    pub(crate) server: String,
    pub(crate) steps: Vec<Step>,
    /// Files of an account that had the new name once and is gone. They are deleted once the rename is done.
    pub(crate) leftovers: Vec<PathBuf>,
}

/// Where a step stands.
#[derive(Clone, Copy, Debug, PartialEq)]
enum At {
    Before,
    After,
    /// Somebody else changed it since, or it is gone.
    Neither,
}

/// How tmux is read and written, so that the steps can be tried without one.
pub(crate) trait Tmux {
    fn get(&self, place: &Place) -> Result<String, String>;
    fn set(&self, place: &Place, value: &str) -> Result<(), String>;
    /// Which server this is, by its pid and start.
    fn server(&self) -> String;
}

fn said(at: &Path, e: std::io::Error) -> String {
    let why = match e.raw_os_error() {
        Some(libc::ENOSPC | libc::EDQUOT) => "the disk is full".into(),
        Some(libc::EACCES | libc::EPERM | libc::EROFS) => "you have no right to write there".into(),
        _ => e.to_string(),
    };
    format!("{} cannot be changed: {why}", crate::store::home_path(&crate::store::shown(at)))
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
                crate::store::home_path(&crate::store::shown(from))
            ),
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

impl Step {
    fn at(&self, tmux: Option<&dyn Tmux>) -> Result<At, String> {
        let side = |v: &str, was: &str, now: &str| match v {
            v if v == now => At::After,
            v if v == was => At::Before,
            _ => At::Neither,
        };
        Ok(match self {
            Step::Move { from, to } => match (from.symlink_metadata().is_ok(), to.symlink_metadata().is_ok()) {
                (true, false) => At::Before,
                (false, true) => At::After,
                // the old folder can be there again, made by a claude that was started on it since
                (true, true) if to.is_dir() => At::After,
                _ => At::Neither,
            },
            Step::Text { file, was, now } => match std::fs::read_to_string(file) {
                Ok(t) => side(&t, was, now),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => At::Neither,
                Err(e) => return Err(said(file, e)),
            },
            Step::Tmux { place, was, now } => match tmux {
                Some(t) => side(&t.get(place)?, was, now),
                None => At::Neither,
            },
        })
    }

    fn go(&self, tmux: &dyn Tmux) -> Result<(), String> {
        match self {
            Step::Move { from, to } => shift(from, to),
            Step::Text { file, now, .. } => rewrite(file, now),
            Step::Tmux { place, now, .. } => tmux.set(place, now),
        }
    }

    fn back(&self, tmux: &dyn Tmux) -> Result<(), String> {
        match self {
            Step::Move { from, to } => shift(to, from),
            Step::Text { file, was, .. } => rewrite(file, was),
            Step::Tmux { place, was, .. } => tmux.set(place, was),
        }
    }
}

/// Why no claude starts in `dir` now: it is being renamed. Every start of cockpit's asks it, as a claude would make the old
/// folder again.
pub(crate) fn under_way(root: &Path, dir: &str) -> Option<String> {
    let note = Note::read(root).ok()??;
    let of = |s: &Step| matches!(s, Step::Move { from, to } if [from, to].into_iter().any(|p| p.as_os_str() == dir));
    note.steps
        .iter()
        .any(of)
        .then(|| format!("account {} is being renamed, try again in a moment", note.old))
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

    /// Drops what the steps left beside the files, then the note, so the rename is over.
    fn close(&self, root: &Path) -> Result<(), String> {
        for s in &self.steps {
            if let Step::Text { file, .. } = s {
                let _ = std::fs::remove_file(beside(file));
            }
        }
        let at = root.join(NOTE);
        std::fs::remove_file(&at).map_err(|e| said(&at, e))?;
        let _ = std::fs::File::open(root).and_then(|d| d.sync_all());
        Ok(())
    }

    /// The last act of a rename whose every step is done.
    fn finish(&self, root: &Path) -> Result<(), String> {
        for f in &self.leftovers {
            match std::fs::remove_file(f) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(said(f, e)),
                _ => {}
            }
        }
        self.close(root)
    }

    /// Takes each step that was done back, the last one first. One that somebody else changed since stays.
    fn undo(&self, root: &Path, tmux: &dyn Tmux) -> Result<(), String> {
        let server = (tmux.server() == self.server).then_some(tmux);
        for s in self.steps.iter().rev() {
            if s.at(server)? == At::After {
                s.back(tmux)?;
            }
        }
        self.close(root)
    }

    /// Writes the note, takes every step, and deletes the note. `held` is asked between the note and the first step, as the
    /// note is what keeps cockpit's own starts off the folder. A step that fails takes the others back.
    pub(crate) fn run(&self, root: &Path, tmux: &dyn Tmux, held: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        self.write(root)?;
        let went = held().and_then(|()| self.steps.iter().try_for_each(|s| s.go(tmux)));
        match went {
            Ok(()) => self.finish(root),
            Err(why) => match self.undo(root, tmux) {
                Ok(()) => Err(format!("Everything is as before: {why}")),
                Err(e) => Err(format!(
                    "It isn't all back yet, open the accounts again to go on: {e}. It stopped because {why}"
                )),
            },
        }
    }

    /// Ends a rename that was cut off: whether it was finished, or else taken back.
    pub(crate) fn settle(&self, root: &Path, tmux: &dyn Tmux) -> Result<bool, String> {
        let server = (tmux.server() == self.server).then_some(tmux);
        for s in &self.steps {
            if s.at(server)? == At::Before {
                return self.undo(root, tmux).map(|()| false);
            }
        }
        self.finish(root).map(|()| true)
    }
}

/// `text`, a JSON file's, with each string that is the folder `old` or lies under it now at `new`, and no other byte
/// changed. None when none is.
pub(crate) fn moved_paths(text: &str, old: &str, new: &str) -> Option<String> {
    let quoted = |p: &str| serde_json::to_string(p).unwrap_or_default();
    let (old, new) = (quoted(old), quoted(new));
    let (old, new) = (old.strip_suffix('"')?, new.strip_suffix('"')?);
    let (mut out, mut rest) = (String::with_capacity(text.len()), text);
    let mut any = false;
    while let Some(i) = rest.find(old) {
        let (head, tail) = (&rest[..i], &rest[i + old.len()..]);
        // a quote that is part of a text, or a folder whose name only starts so, is none
        let ours = !head.ends_with('\\') && tail.starts_with(['"', '/']);
        any |= ours;
        out.push_str(head);
        out.push_str(if ours { new } else { old });
        rest = tail;
    }
    out.push_str(rest);
    any.then_some(out)
}

/// `script`, Claude Code's own stand-in for `rm` in the folder `old`, with its one line that holds the folder's `rm-guard`
/// now at `new`. None when it is not as we know it: the path on another line, or on more than one.
pub(crate) fn moved_guard(script: &str, old: &str, new: &str) -> Option<String> {
    let guard = format!("{old}/rm-guard");
    let mut holds = script.lines().filter(|l| l.contains(old));
    let line = holds.next().filter(|l| l.matches(old).count() == 1 && l.contains(&guard))?;
    holds
        .next()
        .is_none()
        .then(|| script.replacen(line, &line.replacen(old, new, 1), 1))
}
