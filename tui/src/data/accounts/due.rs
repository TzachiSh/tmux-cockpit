//! An account's closing edge, kept until auto mode has acted on it (#2952): the file `<name>.due`
//! beside the account's reading, `<tried> <told> <pid>` on one line. An account's name holds no
//! dot, so no reading has that name. The status line writes it before the reading that closes the
//! account, and `accounts auto-all` removes it as its run starts. The start between the two can
//! fail, or its run can die, so only the file says whether the run took the edge.
use std::io::Write;
use std::path::{Path, PathBuf};

/// The least seconds between two tries of one edge.
const AGAIN: u64 = 60;

/// One edge as its file holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Due {
    /// The unix second of the last try.
    pub tried: u64,
    /// Whether a failure of this edge was said on the client: it is said once.
    pub told: bool,
    /// The process that wrote the file, so its writer can see that another took it.
    pub by: u32,
}

impl Due {
    /// This process's try at `now`.
    pub fn new(now: u64, told: bool) -> Due {
        Due {
            tried: now,
            told,
            by: std::process::id(),
        }
    }

    fn text(self) -> String {
        format!("{} {} {}\n", self.tried, u8::from(self.told), self.by)
    }

    /// Whether the edge may be tried again at `now`. A clock set back since does not hold it.
    pub fn again(self, now: u64) -> bool {
        now.abs_diff(self.tried) >= AGAIN
    }
}

fn path(root: &Path, name: &str) -> PathBuf {
    root.join(super::DIR).join(format!("{name}.due"))
}

/// Whether an edge is kept for any account under `root`.
pub fn any(root: &Path) -> bool {
    let kept = |e: std::io::Result<std::fs::DirEntry>| e.is_ok_and(|e| e.path().extension().is_some_and(|x| x == "due"));
    std::fs::read_dir(root.join(super::DIR)).is_ok_and(|mut d| d.any(kept))
}

/// The edge kept for `name` under `root`, the state folder's `tmux-cockpit/`, or `None`. A file
/// that holds no edge reads as one never tried, so the next try writes it whole.
pub fn read(root: &Path, name: &str) -> Option<Due> {
    let text = std::fs::read_to_string(path(root, name)).ok()?;
    let mut w = text.split_whitespace();
    let mut n = || w.next()?.parse::<u64>().ok();
    Some(match (n(), n(), n()) {
        (Some(tried), Some(told), Some(by)) => Due {
            tried,
            told: told != 0,
            by: by.try_into().unwrap_or(0),
        },
        _ => Due {
            tried: 0,
            told: false,
            by: 0,
        },
    })
}

/// `due` kept for `name`, written as the store writes a file, in the private `accounts/`.
pub fn write(root: &Path, name: &str, due: Due) -> Result<(), String> {
    let dir = root.join(super::DIR);
    crate::store::own_leaf(&dir, crate::store::euid())?;
    let tmp = dir.join(format!(".{name}.due.{}", due.by));
    let text = due.text();
    crate::store::replace_file(&dir, &tmp, &path(root, name), text.as_bytes())
        .map_err(|(p, e)| format!("cannot write {}: {e}", crate::store::shown(&p)))
}

/// Marks the edge `mine` as told, if it is still kept. Written into the file that is there, never as
/// a new one: a run that takes the edge at this moment has unlinked it, and it stays gone.
pub fn tell(root: &Path, name: &str, mine: Due) {
    if read(root, name) == Some(mine)
        && let Ok(mut f) = std::fs::OpenOptions::new().write(true).open(path(root, name))
    {
        let _ = f.write_all(Due { told: true, ..mine }.text().as_bytes());
    }
}

/// Removes the edge kept for `name` and gives it back: `None` when there was none, or when
/// another process removed it first, so of two runs one alone goes on.
pub fn take(root: &Path, name: &str) -> Option<Due> {
    let due = read(root, name)?;
    std::fs::remove_file(path(root, name)).ok().map(|()| due)
}
