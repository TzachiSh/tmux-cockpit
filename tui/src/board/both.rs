//! What a person writes on the board, in a file that all boards own together (#3281, #1507): one may be open on a computer
//! and one on a phone. Each change reads the file, changes it and writes it under one lock, so no board works on old words.

use super::write_own;
use crate::store::{Held, hold};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long a change waits for another board, which holds the lock for a read and a write of one small file.
pub const LOCK_WAIT: Duration = Duration::from_millis(200);

/// The file, as this board knows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Both {
    pub path: Option<PathBuf>,
    /// its text as this board read or wrote it last, none when there was none
    had: Option<String>,
    /// it did not take the last change
    pub unsaved: bool,
    /// another board held the lock for all of [`LOCK_WAIT`], so the next try does not wait
    stuck: bool,
}

impl Both {
    pub fn at(path: Option<PathBuf>) -> Self {
        Both { path, ..Both::default() }
    }

    /// Whether the file held something at this board's last read or write.
    pub fn there(&self) -> bool {
        self.had.is_some()
    }

    fn lock(&mut self) -> Option<Held> {
        let wait = if self.stuck { Duration::ZERO } else { LOCK_WAIT };
        let held = lock(self.path.as_ref()?.parent()?, wait);
        self.stuck = held.is_none();
        held
    }
}

/// The lock of all the files in `dir`.
pub(crate) fn lock(dir: &Path, wait: Duration) -> Option<Held> {
    use std::os::unix::fs::DirBuilderExt;
    if crate::data::readonly() {
        return None;
    }
    let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir); // the open says it
    hold(std::fs::File::open(dir).ok()?, libc::LOCK_EX, wait).ok()
}

/// Where the cursor `cur` of `was` stands in `now`: at the end when it was there.
pub fn moved(was: &str, now: &str, cur: usize) -> usize {
    let at = if cur >= was.len() { now.len() } else { cur.min(now.len()) };
    (0..=at).rev().find(|&i| now.is_char_boundary(i)).unwrap_or(0)
}

pub trait Shared {
    fn both(&mut self) -> &mut Both;
    /// The file's text, none when there is nothing to keep.
    fn line(&self) -> Option<String>;
    /// Another board wrote `now`: this one goes on with that. False when it can't, and then the file is not written.
    fn take(&mut self, now: Option<&str>) -> bool;

    /// Takes over what another board wrote since. False when that can't be.
    fn read(&mut self) -> bool {
        let Some(path) = &self.both().path else {
            return false;
        };
        let now = match std::fs::read_to_string(path) {
            Ok(t) => Some(t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return false,
        };
        if now == self.both().had {
            return true;
        }
        if !self.take(now.as_deref()) {
            return false;
        }
        (self.both().had, self.both().unsaved) = (now, false);
        true
    }

    /// One change: read, `change`, written, with no other board between. A file that can't be written loses nothing here,
    /// and the next change or read of it tries again.
    fn with(&mut self, change: impl FnOnce(&mut Self))
    where
        Self: Sized,
    {
        let lock = self.both().lock();
        let mine = lock.is_some() && self.read();
        change(self);
        let line = self.line();
        let both = self.both();
        both.unsaved = line != both.had;
        let Some(path) = both.path.as_ref().filter(|_| mine && both.unsaved) else {
            return;
        };
        let done = match &line {
            Some(l) => write_own(path, l.as_bytes()),
            None => std::fs::remove_file(path),
        };
        match done {
            Ok(()) => (both.had, both.unsaved) = (line, false),
            Err(e) => super::log(&format!("cockpit-tui: board: what was typed is not kept: {e}")),
        }
    }
}
