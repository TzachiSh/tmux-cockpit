//! The pane's kept file, written by the panel itself (#3428): while it runs, at a pause in what a person does, and
//! at each way out. cockpit-panel names the file in `COCKPIT_PANEL_KEPT` and only reads it. So a panel that a power
//! cut, a crash or a `kill -9` ends leaves what was typed up to the last pause, and the next panel on the pane
//! brings it back.
//!
//! One panel writes one file. A file that is not as this panel saw it last is another panel's: this one then
//! writes no more, and its work takes the way of a panel that can't keep its state, into a tmux buffer.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

/// How long nothing must happen in the panel before what changed is written.
pub const PAUSE_MS: u64 = 300;
/// The longest that a change waits for such a pause.
pub const LATEST_MS: u64 = 2000;

/// A file's size and time.
type Stamp = (u64, std::time::SystemTime);

/// Each file that a panel of this process opened on: as the panel saw it last, at its open and after each write,
/// none when there was none. No entry: another panel wrote it since, and this one writes it no more.
static SEEN: Mutex<Vec<(PathBuf, Option<Stamp>)>> = Mutex::new(Vec::new());

fn stamp(p: &Path) -> Option<Stamp> {
    let m = std::fs::symlink_metadata(p).ok()?;
    Some((m.len(), m.modified().ok()?))
}

/// The panel opens on the kept file `to`, before its first frame: the file as it is now is the one that this
/// panel read, and its own to write over.
pub fn open(to: &Path) {
    if let Ok(mut seen) = SEEN.lock() {
        seen.retain(|(p, _)| p != to);
        seen.push((to.into(), stamp(to)));
    }
}

/// The kept file's text: the state `body`, a line with "pane:" and the `claude`, the `folder` up to a NUL, and the
/// work as `text`. None when that is more than a kept file may hold.
pub fn text(body: &str, claude: &str, folder: &str, text: &str) -> Option<String> {
    let all = format!("{body}{claude}\n{folder}\0{text}");
    (all.len() as u64 <= super::action::HIDE_MAX).then_some(all)
}

/// Writes `text` as the kept file `to`, flushed to the disk, or removes the file when there is nothing to keep. It
/// waits `wait` for the folder's lock: with no wait and no lock it is [`std::io::ErrorKind::WouldBlock`], and
/// after a wait it writes without one, as a way out must not lose the work. True when the file holds `text` now,
/// false when there is none.
pub fn put(to: &Path, text: Option<&str>, wait: Duration) -> std::io::Result<bool> {
    let other = || std::io::Error::other("another panel saved words for this pane");
    let mut seen = SEEN.lock().map_err(|_| std::io::Error::other("the panel's save failed before"))?;
    let at = seen.iter().position(|(p, _)| p == to).ok_or_else(other)?;
    let dir = to.parent().ok_or_else(|| std::io::Error::other("the kept file has no folder"))?;
    let lock = crate::board::both::lock(dir, wait);
    if lock.is_none() && wait.is_zero() {
        return Err(std::io::ErrorKind::WouldBlock.into());
    }
    let now = stamp(to);
    // checked at the write: a file that is gone is nobody's, one that is not as this panel saw it is another's
    if now.is_some() && seen[at].1 != now {
        seen.swap_remove(at);
        return Err(other());
    }
    match text {
        Some(text) => crate::board::write_own_flushed(to, text.as_bytes())?,
        None if now.is_some() => std::fs::remove_file(to)?,
        None => {}
    }
    seen[at].1 = stamp(to);
    Ok(text.is_some())
}

/// When the panel's loop writes: [`PAUSE_MS`] after the last thing that happened, and [`LATEST_MS`] after the
/// first one that is not written yet.
#[derive(Default)]
pub struct Saver {
    /// the first and the last thing that happened since the last write, in the loop's milliseconds
    waits: Option<(u64, u64)>,
    /// what the file holds, by its text with no time in it. The outer none: nothing was written yet
    wrote: Option<Option<String>>,
    /// it said once that it can't save
    said: bool,
}

impl Saver {
    /// Something happened at `now` that may have changed what the panel holds.
    pub fn touch(&mut self, now: u64) {
        self.waits = Some((self.waits.map_or(now, |w| w.0), now));
    }

    /// When the next write is due.
    pub fn due(&self) -> Option<u64> {
        self.waits.map(|(first, last)| (last + PAUSE_MS).min(first + LATEST_MS))
    }

    /// Writes when a write is due at `now` and the file would change. `of` gives the file's text for a time in
    /// seconds, and none with nothing to keep. What a person is to be told comes back, once.
    pub fn save(&mut self, to: &Path, of: impl Fn(u64) -> Option<String>, now: u64, clock: u64) -> Option<String> {
        if self.due().is_none_or(|due| due > now) {
            return None;
        }
        self.waits = None;
        let same = of(0);
        if self.wrote.as_ref() == Some(&same) {
            return None;
        }
        match put(to, of(clock).as_deref(), Duration::ZERO) {
            Ok(_) => self.wrote = Some(same),
            // the folder is busy, or COCKPIT_READONLY is set: later
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => self.waits = Some((now, now + LATEST_MS - PAUSE_MS)),
            Err(e) if !std::mem::replace(&mut self.said, true) => {
                return Some(format!("Not saved while you type: {e}. esc puts yours in tmux's paste list"));
            }
            Err(_) => {}
        }
        None
    }
}
