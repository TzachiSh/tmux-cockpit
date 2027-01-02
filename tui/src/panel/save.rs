//! The pane's kept file, written by the panel itself (#3428): while it runs, at a pause in what a person does, and
//! at each way out. cockpit-panel names the file in `COCKPIT_PANEL_KEPT` and only reads it. So a panel that a power
//! cut, a crash or a `kill -9` ends leaves what was typed up to the last pause, and the next panel on the pane
//! brings it back.
//!
//! One rule for every write: a panel writes over a file, or removes it, only when it holds what the file holds.
//! That is so when there was no file as it opened ([`open`]), when it read the file and took its work in
//! ([`took`]), and when it wrote the file itself and the file is still as it left it. Any other file stays as it
//! is, and the panel's work takes the way of a panel that can't keep its state, into a tmux buffer.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

/// How the note of a save that failed begins.
const NOT_SAVED: &str = "Not saved while you type";

/// How long nothing must happen in the panel before what changed is written.
pub const PAUSE_MS: u64 = 300;
/// The longest that a change waits for such a pause.
pub const LATEST_MS: u64 = 2000;

/// A file's size and time.
type Stamp = (u64, std::time::SystemTime);

/// The files that a panel of this process may write, each as the panel saw it last, none when there was none.
static OWN: Mutex<Vec<(PathBuf, Option<Stamp>)>> = Mutex::new(Vec::new());

fn stamp(p: &Path) -> Option<Stamp> {
    let m = std::fs::symlink_metadata(p).ok()?;
    Some((m.len(), m.modified().ok()?))
}

fn own(to: &Path, saw: Option<Stamp>) {
    if let Ok(mut all) = OWN.lock() {
        all.retain(|(p, _)| p != to);
        all.push((to.into(), saw));
    }
}

/// The panel opens with `to` as its pane's kept file. With no file there it has nothing to lose, and may write
/// it. A file that is there is not the panel's until [`took`].
pub fn open(to: &Path) {
    if stamp(to).is_none() {
        own(to, None);
    }
}

/// The panel read `to` and holds the work that is in it, so it may write the file from now on.
pub fn took(to: &Path) {
    own(to, stamp(to));
}

fn mark(saw: Option<Stamp>) -> String {
    let nanos = |t: std::time::SystemTime| t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    saw.map_or("none".into(), |(len, at)| format!("{len} {}", nanos(at)))
}

/// What this panel knows of `to`, for the panel that comes back after its send ([`same`]): the file as it is
/// now when it is the panel's, and none when it is another's.
pub fn knows(to: &Path) -> Option<String> {
    let all = OWN.lock().ok()?;
    let (_, saw) = all.iter().find(|(p, _)| p == to)?;
    (*saw == stamp(to)).then(|| mark(*saw))
}

/// Whether `to` is a file, and still the one that the panel before knew as `knew` ([`knows`]).
pub fn same(to: &Path, knew: &str) -> bool {
    stamp(to).is_some_and(|now| mark(Some(now)) == knew)
}

/// The kept file's text: the state `body`, a line with "pane:" and the `claude`, the `folder` up to a NUL, and the
/// work as `text`. None when that is more than a kept file may hold.
pub fn text(body: &str, claude: &str, folder: &str, text: &str) -> Option<String> {
    let all = format!("{body}{claude}\n{folder}\0{text}");
    (all.len() as u64 <= super::action::HIDE_MAX).then_some(all)
}

/// Writes `text` as the kept file `to`, flushed to the disk, or removes the file when the panel holds nothing. It
/// waits for the folder's lock as a board's write does, and then writes without one, as a way out must not lose
/// the work. An error when the file is not the panel's to write (the module's rule), and then it stays as it is.
/// True when the file holds `text` now, false when there is none.
pub fn put(to: &Path, text: Option<&str>) -> std::io::Result<bool> {
    let other = std::io::Error::other;
    let mut all = OWN.lock().map_err(|_| other("a save of the panel failed before"))?;
    let at = all.iter().position(|(p, _)| p == to);
    let at = at.ok_or_else(|| other("the kept work of before is still in its file"))?;
    let dir = to.parent().ok_or_else(|| other("the kept file has no folder"))?;
    let _lock = crate::board::both::lock(dir, crate::board::both::LOCK_WAIT);
    let now = stamp(to);
    // checked at the write: a file that is gone is nobody's, one that is not as this panel saw it is another's
    if now.is_some() && all[at].1 != now {
        all.swap_remove(at);
        return Err(other("another panel saved words for this pane"));
    }
    let done = match text {
        Some(text) => crate::board::write_own_flushed(to, text.as_bytes()),
        None if now.is_some() => std::fs::remove_file(to),
        None => Ok(()),
    };
    // after the rename, whatever the flush of the folder said: the file is this panel's
    all[at].1 = stamp(to);
    done.map(|()| text.is_some())
}

/// Held by the thread of a [`Saver`] while it writes, and whether a way out has stopped it.
static WRITING: Mutex<()> = Mutex::new(());
static STOPPED: AtomicBool = AtomicBool::new(false);

/// Stops the thread that saves, for a way out, which writes last: it waits for a write that is under way, and no
/// later one starts. The terminal's hangup calls it too, from its own thread.
pub fn stop() {
    STOPPED.store(true, Ordering::SeqCst);
    drop(WRITING.lock());
}

/// The panel stays after all, and saves again.
pub fn go() {
    STOPPED.store(false, Ordering::SeqCst);
}

/// Saves the panel's work while it is open: [`PAUSE_MS`] after the last thing that happened, and [`LATEST_MS`]
/// after the first one that is not written yet. A thread of its own writes, one text after the other, so a slow
/// disk holds back neither a key nor the screen.
pub struct Saver {
    jobs: Sender<Option<String>>,
    /// how each write went, in their order: whether it wrote, and an error says whether the same write may work
    /// later
    went: Receiver<Result<bool, (bool, String)>>,
    /// writes that the thread has not answered for, and when the loop looks for the answer next
    out: (usize, u64),
    /// the first and the last thing that happened since the last write, in the loop's milliseconds
    waits: Option<(u64, u64)>,
    /// what was handed to the thread last, by its text with no time in it. The outer none: nothing yet
    wrote: Option<Option<String>>,
    /// the note that said once that it can't save, until a save works again
    said: Option<String>,
}

impl Saver {
    /// Starts the thread that writes `to`.
    pub fn start(to: PathBuf) -> Self {
        let (jobs, todo) = channel::<Option<String>>();
        let (says, went) = channel();
        std::thread::spawn(move || {
            for text in todo {
                let _writing = WRITING.lock();
                let stopped = STOPPED.load(Ordering::SeqCst);
                let went = if stopped {
                    Ok(false)
                } else {
                    put(&to, text.as_deref()).map(|_| true)
                };
                // what the module's rule refuses stays refused, and the disk's own error may pass
                let _ = says.send(went.map_err(|e| (e.kind() != std::io::ErrorKind::Other, e.to_string())));
            }
        });
        Self {
            jobs,
            went,
            out: (0, 0),
            waits: None,
            wrote: None,
            said: None,
        }
    }

    /// Something happened at `now` that may have changed what the panel holds.
    pub fn touch(&mut self, now: u64) {
        self.waits = Some((self.waits.map_or(now, |w| w.0), now));
    }

    /// What the panel holds is written once more, at the latest time: the write of before failed, or a way out
    /// that had begun skipped it and the panel stays.
    pub fn again(&mut self, now: u64) {
        self.wrote = None;
        self.waits = Some((now, now + LATEST_MS));
    }

    /// When the next write is due.
    fn write_due(&self) -> Option<u64> {
        self.waits.map(|(first, last)| (last + PAUSE_MS).min(first + LATEST_MS))
    }

    /// When the loop is to call [`Self::save`] next: for a write that is due, or to hear how one went.
    pub fn due(&self) -> Option<u64> {
        let hears = (self.out.0 > 0).then_some(self.out.1);
        self.write_due().into_iter().chain(hears).min()
    }

    /// Hands the thread a write when one is due at `now` and the file would change. `of` gives the file's text
    /// for a time in seconds, none with nothing to keep, and an error for work that no file can keep: then
    /// nothing is written and the file of before stays. What a person is to be told comes back, once: an error
    /// with the note, and `Ok` with that note when a write worked after it, so its text goes and a later fault
    /// says so again.
    pub fn save(
        &mut self,
        of: impl Fn(u64) -> Result<Option<String>, &'static str>,
        now: u64,
        clock: u64,
    ) -> Option<Result<String, String>> {
        let (mut failed, mut well) = (None, false);
        while let Ok(went) = self.went.try_recv() {
            self.out.0 = self.out.0.saturating_sub(1);
            match went {
                Ok(wrote) => well |= wrote,
                Err((later, why)) => {
                    if later {
                        self.again(now);
                    }
                    well = false;
                    failed = failed.or(Some(why));
                }
            }
        }
        // a slow disk answers later: the loop looks again, a few times a second
        self.out.1 = now + PAUSE_MS;
        if self.write_due().is_some_and(|due| due <= now) {
            self.waits = None;
            match (of(0), of(clock)) {
                (Ok(same), Ok(text)) if self.wrote.as_ref() != Some(&same) => {
                    self.wrote = Some(same);
                    if self.jobs.send(text).is_ok() {
                        self.out.0 += 1;
                    }
                }
                (Err(why), _) | (_, Err(why)) => failed = failed.or(Some(why.into())),
                _ => {}
            }
        }
        match failed {
            Some(why) if self.said.is_none() => {
                let note = format!("{NOT_SAVED}: {why}. esc puts yours in tmux's paste list");
                self.said = Some(note.clone());
                Some(Err(note))
            }
            None if well => self.said.take().map(Ok),
            _ => None,
        }
    }
}
