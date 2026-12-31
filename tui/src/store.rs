//! The storage contract (#1020): a key-value store with revisions behind one
//! trait, so a NATS JetStream KV backend can replace [`LocalStore`] later
//! without changing callers. An ask's wait is its one caller ([`crate::ask::answer`], #1507).
//! contracts/README.md maps
//! each method to NATS KV and says what [`Store::watch`] promises.
use serde_json::Value;
use std::fs::{DirBuilder, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

/// Longest key in bytes: with `~lock` or `~tmp` it stays under a file name's 255.
pub const KEY_MAX: usize = 200;
/// Largest store file. A put whose file would be larger is refused, since a
/// read refuses one too.
pub const FILE_MAX: u64 = 64 * 1024;
const HEAD: &str = "cockpit-store 1";

/// Dotted tokens, each non-empty `[a-z0-9_-]`: a NATS subject with no
/// wildcard, and a file name with no `/` and no leading dot. Lower case only, a
/// rule chosen while macOS was supported: its file system folds case, so `agent.A`
/// and `agent.a` would have shared one file there.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key(String);

/// A refused key and why.
#[derive(Debug, PartialEq, Eq)]
pub struct KeyError {
    pub key: String,
    pub why: &'static str,
}

impl std::fmt::Display for KeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "store key {:?}: {}", self.key, self.why)
    }
}

impl std::error::Error for KeyError {}

impl Key {
    pub fn new(key: &str) -> Result<Key, KeyError> {
        let bad = |why| Err(KeyError { key: key.to_string(), why });
        let token = |t: &str| {
            !t.is_empty()
                && t.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
        };
        if key.len() > KEY_MAX {
            return bad("longer than 200 bytes");
        }
        if !key.split('.').all(token) {
            return bad("not dotted tokens of [a-z0-9_-]");
        }
        Ok(Key(key.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Strictly below `prefix`, as NATS's `prefix.>` matches.
    pub fn is_under(&self, prefix: &Key) -> bool {
        self.0.strip_prefix(&prefix.0).is_some_and(|rest| rest.starts_with('.'))
    }
}

impl std::fmt::Display for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Compared for equality only: a NATS revision is the stream's sequence and
/// skips; [`LocalStore`] counts up per key and never hands one out twice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Revision(pub u64);

#[derive(Debug)]
pub enum PutError {
    /// The key's revision is not the one expected; `None` when it has no value.
    Conflict { current: Option<Revision> },
    /// Another writer held the key past the wait; try again.
    Busy,
    /// The value would not read back: its file passes [`FILE_MAX`].
    TooLarge,
    /// `path` is the file or folder the call failed on.
    Io { path: PathBuf, error: io::Error },
    /// The store's folder could not be made, or is no private folder of the user's
    /// ([`own_leaf`]): the line says why. A root that cannot be made lands here, not in `Io`.
    Refused(String),
}

impl std::fmt::Display for PutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PutError::Conflict { current: Some(r) } => write!(f, "conflict: the key is at revision {}", r.0),
            PutError::Conflict { current: None } => write!(f, "conflict: the key has no value"),
            PutError::Busy => write!(f, "busy: another writer holds the key"),
            PutError::TooLarge => write!(f, "too large: the value's file passes {FILE_MAX} bytes"),
            PutError::Io { path, error } => write!(f, "{}: {error}", path.display()),
            PutError::Refused(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for PutError {}

/// An io error as a [`PutError`] that names `path`.
fn at(path: &Path) -> impl FnOnce(io::Error) -> PutError + '_ {
    move |error| PutError::Io {
        path: path.to_path_buf(),
        error,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub key: Key,
    pub value: Value,
    pub revision: Revision,
}

/// The receiving end of [`Store::watch`]; dropping it stops the watch.
pub struct Watch {
    rx: mpsc::Receiver<Update>,
    stop: Arc<AtomicBool>,
}

impl Watch {
    /// For a backend: its sender feeds `rx`, and it stops once `stop` is set.
    pub fn new(rx: mpsc::Receiver<Update>, stop: Arc<AtomicBool>) -> Watch {
        Watch { rx, stop }
    }

    pub fn try_recv(&self) -> Option<Update> {
        self.rx.try_recv().ok()
    }

    pub fn recv_timeout(&self, wait: Duration) -> Option<Update> {
        self.rx.recv_timeout(wait).ok()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Callers hold this trait, never a backend. Values are the JSON contracts/
/// describes, checked by no one at run time.
pub trait Store: Send + Sync {
    /// `None` for a missing key and for one whose stored form cannot be read.
    fn get(&self, key: &Key) -> Option<(Value, Revision)>;
    /// `expected: None` creates only; `Some(r)` replaces only revision `r`.
    fn put_if_revision(&self, key: &Key, value: &Value, expected: Option<Revision>) -> Result<Revision, PutError>;
    /// The latest value of each key under `prefix`, then later changes.
    fn watch(&self, prefix: &Key) -> Watch;
}

/// An XDG base folder: `var` (XDG_STATE_HOME, XDG_CONFIG_HOME) when it is
/// absolute, else `$HOME/<fallback>`. A relative value is ignored, as the XDG
/// spec says; `None` without either. The one rule for both homes (#1508). The shell's copy
/// for the state folder is `scripts/lib/xdg.sh`'s `state_home` (#1588).
pub fn xdg_dir(var: Option<&str>, home: Option<&str>, fallback: &str) -> Option<PathBuf> {
    xdg_by(var, home, fallback).map(|(dir, _)| dir)
}

/// Which of the two decided the folder of [`xdg_by`].
pub enum By {
    Var,
    Home,
}

/// The folder of [`xdg_dir`], and what decided it.
pub fn xdg_by(var: Option<&str>, home: Option<&str>, fallback: &str) -> Option<(PathBuf, By)> {
    match (var, home) {
        (Some(s), _) if s.starts_with('/') => Some((PathBuf::from(s), By::Var)),
        (_, Some(h)) if h.starts_with('/') => Some((Path::new(h).join(fallback), By::Home)),
        _ => None,
    }
}

/// `tmux-cockpit` in the state folder of [`xdg_dir`], the plugin's own state: the store's
/// folder, and the hook's (`crate::hook`). None with no state folder.
pub fn state_root(state_home: Option<&str>, home: Option<&str>) -> Option<PathBuf> {
    Some(xdg_dir(state_home, home, ".local/state")?.join("tmux-cockpit"))
}

/// `$XDG_STATE_HOME/tmux-cockpit/store`, else `$HOME/.local/state/...`, by [`state_root`].
pub fn root_from(state_home: Option<&str>, home: Option<&str>) -> Option<PathBuf> {
    Some(state_root(state_home, home)?.join("store"))
}

/// One file per key under a 0700 folder: a version line, `rev <n>`, the value
/// as one line of JSON. Beside it `<key>~lock`, which holds the last revision
/// written, and, mid-write, `<key>~tmp`.
#[derive(Clone, Debug)]
pub struct LocalStore {
    root: PathBuf,
    lock_wait: Duration,
    poll: Duration,
}

impl LocalStore {
    /// Refuses a relative root, which would land in the cwd.
    pub fn new(root: impl Into<PathBuf>) -> io::Result<LocalStore> {
        let root = root.into();
        if !root.is_absolute() {
            let msg = format!("store root must be absolute: {}", root.display());
            return Err(io::Error::new(io::ErrorKind::InvalidInput, msg));
        }
        Ok(LocalStore {
            root,
            lock_wait: Duration::from_secs(1),
            poll: Duration::from_millis(250),
        })
    }

    /// At [`root_from`] the environment's XDG_STATE_HOME and HOME.
    pub fn at_default_root() -> Option<LocalStore> {
        let var = |k| std::env::var(k).ok();
        LocalStore::new(root_from(var("XDG_STATE_HOME").as_deref(), var("HOME").as_deref())?).ok()
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn path(&self, key: &Key) -> PathBuf {
        self.root.join(&key.0)
    }

    /// `~` is in no key, so these names never collide with one.
    pub fn lock_path(&self, key: &Key) -> PathBuf {
        self.root.join(format!("{}~lock", key.0))
    }

    pub fn temp_path(&self, key: &Key) -> PathBuf {
        self.root.join(format!("{}~tmp", key.0))
    }

    /// The key's lock: [`hold`] with LOCK_EX, a wait that ran out being [`PutError::Busy`].
    fn lock(&self, key: &Key) -> Result<(Held, PathBuf), PutError> {
        let path = self.lock_path(key);
        let f = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)
            .map_err(at(&path))?;
        if !f.metadata().map_err(at(&path))?.is_file() {
            return Err(at(&path)(io::Error::other("the lock is not a regular file")));
        }
        match hold(f, libc::LOCK_EX, self.lock_wait) {
            Ok(held) => Ok((held, path)),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Err(PutError::Busy),
            Err(e) => Err(at(&path)(e)),
        }
    }

    /// Under the key's lock only, so `~tmp` has one writer: a killed writer's
    /// leftover is removed first. 0600 is passed to the create, which a umask
    /// can only narrow; fsync, then a rename the old file is replaced by whole.
    fn replace(&self, key: &Key, text: &str) -> Result<(), PutError> {
        replace_file(&self.root, &self.temp_path(key), &self.path(key), text.as_bytes())
            .map_err(|(path, error)| PutError::Io { path, error })
    }
}

/// `bytes` as the whole of `path` in `dir`, through `tmp` beside it ([`write_temp`]),
/// then a rename the old file is replaced by whole. The error names the path it failed
/// at. The caller keeps `tmp` to one writer: the store under the key's lock,
/// `ask::rules::accept` by its own name (#1508).
pub fn replace_file(dir: &Path, tmp: &Path, path: &Path, bytes: &[u8]) -> Result<(), (PathBuf, io::Error)> {
    replace_if(dir, tmp, path, bytes, || true).map(|_| ())
}

/// [`replace_file`] only when `same`, asked right before the rename, says yes. On its no, which
/// is `Ok(false)`, `tmp` is removed and `path` is left as it is.
pub fn replace_if(dir: &Path, tmp: &Path, path: &Path, bytes: &[u8], same: impl FnOnce() -> bool) -> Result<bool, (PathBuf, io::Error)> {
    write_temp(tmp, bytes)?;
    if !same() {
        return std::fs::remove_file(tmp).map(|()| false).map_err(|e| (tmp.to_path_buf(), e));
    }
    if let Err(e) = std::fs::rename(tmp, path) {
        let _ = std::fs::remove_file(tmp);
        return Err((path.to_path_buf(), e));
    }
    // The rename reaches the disk with the folder's own fsync.
    let synced = File::open(dir).and_then(|d| d.sync_all());
    synced.map(|()| true).map_err(|e| (dir.to_path_buf(), e))
}

/// A path as a refusal line shows it: [`crate::pick::clean`] drops a newline and any other
/// character [`crate::pick::breaks_line`] names, so the line stays one line.
pub fn shown(p: &Path) -> String {
    crate::pick::clean(&p.display().to_string())
}

/// A path as a message shows it: the home folder, itself or at the start of a path under it, as `~`. The shell's is
/// `home_path` in scripts/lib/fmt.sh.
pub fn home_path(path: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let home = home.trim_end_matches('/');
    match path.strip_prefix(home) {
        Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with('/')) => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// The user this runs as, who owns every private folder ([`own_dir`]).
pub fn euid() -> u32 {
    // SAFETY: geteuid takes no argument and cannot fail.
    unsafe { libc::geteuid() }
}

/// A private folder, made 0700 when missing, then held to the rule of [`present_dir`]. The
/// message store's folders are such folders (#1575).
pub fn own_dir(dir: &Path, me: u32) -> Result<(), String> {
    match DirBuilder::new().mode(0o700).create(dir) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => {
            return Err(format!("cannot make {}: {e}", shown(dir)));
        }
        _ => {}
    }
    if present_dir(dir, me)? {
        Ok(())
    } else {
        Err(format!("cannot make {}: it was removed as it was made", shown(dir)))
    }
}

/// A private folder at the end of a path: its missing parents made 0700 first, then the folder
/// itself held by [`own_dir`]. A parent found is taken as it is: the shell makes the plugin's
/// state root with the default mode, so only the leaf is held to the private-folder check (#1712).
pub fn own_leaf(dir: &Path, me: u32) -> Result<(), String> {
    if let Some(parent) = dir.parent() {
        let made = DirBuilder::new().recursive(true).mode(0o700).create(parent);
        made.map_err(|e| format!("cannot make {}: {e}", shown(parent)))?;
    }
    own_dir(dir, me)
}

/// Whether the private folder `dir` is there. One that is there must be a folder of user `me`,
/// not a link, with no group or other bits, or it is a refusal. A read checks its folders so
/// and makes none of them. A refusal ends with what to do about it ([`flaw`]), and every caller
/// shows it as it is (#1933).
pub fn present_dir(dir: &Path, me: u32) -> Result<bool, String> {
    check_dir(dir, me).map_err(|(why, _)| why)
}

/// [`present_dir`], with whether the refusal is only of a folder of the user's own that others can open.
pub(crate) fn check_dir(dir: &Path, me: u32) -> Result<bool, (String, bool)> {
    let m = match std::fs::symlink_metadata(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        m => m.map_err(|e| (format!("cannot read {}: {e}", shown(dir)), false))?,
    };
    match flaw(m.file_type().is_symlink(), m.is_dir(), m.uid(), m.mode(), me) {
        Some((why, open)) => Err((format!("{} is not a private folder: it {why}", shown(dir)), open)),
        None => Ok(true),
    }
}

/// Why a folder is no private folder of user `me`, then what to do about it, or `None` (#1933).
/// The owner is checked before the mode, so `chmod 700 it` is said only of the user's own folder. With
/// it, whether that is what to do.
fn flaw(link: bool, dir: bool, uid: u32, mode: u32, me: u32) -> Option<(String, bool)> {
    if link {
        Some(("is a symbolic link: remove it or pick another path".into(), false))
    } else if !dir {
        Some(("is not a folder: remove it or pick another path".into(), false))
    } else if uid != me {
        Some((format!("belongs to uid {uid}: pick another path"), false))
    } else if mode & 0o077 != 0 {
        Some((format!("has mode {:o}: chmod 700 it", mode & 0o777), true))
    } else {
        None
    }
}

/// `bytes` as the new file `path` in `dir`, through `tmp` beside it ([`write_temp`]), then
/// link(2), which never replaces: `Ok(false)` when a name is there already, a dangling link
/// too, and that name is left as it is. `tmp` is removed either way. On `Err` a file this call
/// linked at `path` is unlinked again. The error names `path` exactly when that unlink failed,
/// with the unlink's error, as the file may be left there. Every other error names `tmp` or
/// `dir`, where the call failed, and leaves no new file (#1575).
pub fn create_file(dir: &Path, tmp: &Path, path: &Path, bytes: &[u8]) -> Result<bool, (PathBuf, io::Error)> {
    write_temp(tmp, bytes)?;
    let linked = std::fs::hard_link(tmp, path);
    let removed = std::fs::remove_file(tmp);
    let made = match linked {
        Ok(()) => true,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
        Err(e) => return Err((dir.to_path_buf(), e)),
    };
    if let Err(e) = removed {
        // a second name of the new file would outlive the call: take the new one back
        if made && let Err(u) = std::fs::remove_file(path) {
            return Err((path.to_path_buf(), u));
        }
        return Err((tmp.to_path_buf(), e));
    }
    if made && let Err(e) = File::open(dir).and_then(|d| d.sync_all()) {
        // the link may not reach the disk: take the new name back, as above
        if let Err(u) = std::fs::remove_file(path) {
            return Err((path.to_path_buf(), u));
        }
        return Err((dir.to_path_buf(), e));
    }
    Ok(made)
}

/// The time in ms at the front of `name`, `<13 digits>-<rest>`, and the rest: such names sort by
/// time. `None` for any other name.
pub fn stamped(name: &str) -> Option<(u64, &str)> {
    let (ms, rest) = name.split_once('-')?;
    if ms.len() != 13 || !ms.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((ms.parse().ok()?, rest))
}

/// How many `what` to keep, by the tmux option `option` as tmux gave it: `default` when it is
/// unset. The error names an option that is no whole number of 1 or more, so nothing is pruned
/// by a guess.
pub fn keep_count(option: &str, what: &str, value: &str, default: usize) -> Result<usize, String> {
    match value.parse::<usize>() {
        _ if value.is_empty() => Ok(default),
        Ok(n) if n > 0 => Ok(n),
        _ => {
            let v = crate::layout::restore::escaped(value);
            Err(format!("{option} is '{v}': a whole number of {what}, 1 or more"))
        }
    }
}

/// Removes the files `names` in `dir`, one already gone being no error, as two panels may prune at
/// once. It stops at the first it cannot remove, and names it. Gives how many it removed.
pub fn remove_names(dir: &Path, names: &[&str]) -> Result<usize, String> {
    let mut gone = 0;
    for name in names {
        let path = dir.join(name);
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(format!("cannot remove {}: {e}", shown(&path))),
            done => gone += usize::from(done.is_ok()),
        }
    }
    Ok(gone)
}

/// `bytes` as the new file `tmp`, synced: a killed writer's leftover `tmp` is removed
/// first, and `tmp` again on a failure. 0600 is passed to the create, which a umask can
/// only narrow. The first step of [`replace_file`] and [`create_file`].
fn write_temp(tmp: &Path, bytes: &[u8]) -> Result<(), (PathBuf, io::Error)> {
    let at = |e: io::Error| (tmp.to_path_buf(), e);
    match std::fs::remove_file(tmp) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(at(e)),
        _ => {}
    }
    let written = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(tmp)
        .and_then(|mut f| f.write_all(bytes).and_then(|_| f.sync_all()));
    if written.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    written.map_err(at)
}

/// The last revision a put wrote for the key, kept in its lock file; 0 when
/// the lock holds none it can read.
fn last_written(lock: &File) -> u64 {
    use std::os::unix::fs::FileExt;
    let mut buf = [0u8; 21];
    let n = lock.read_at(&mut buf, 0).unwrap_or(0);
    let text = std::str::from_utf8(&buf[..n]).unwrap_or("");
    let digits = text.strip_suffix('\n').unwrap_or("");
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return 0;
    }
    digits.parse().unwrap_or(0)
}

/// Digits first, then the cut: revisions never get shorter, so a kill between
/// the two leaves a whole number in the lock, never an empty one.
fn record_written(lock: &File, rev: Revision) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    let line = format!("{}\n", rev.0);
    lock.write_all_at(line.as_bytes(), 0)?;
    lock.set_len(line.len() as u64)?;
    lock.sync_data()
}

/// A `flock` of `how` (`LOCK_EX` or `LOCK_SH`) on `f`, taken with LOCK_NB and retried every
/// 5 ms until `wait` runs out: a holder that hangs must not hang every other one. A wait that
/// ran out is `WouldBlock`. The store's key lock, and the layout saves' folder lock (#1691).
pub(crate) fn hold(f: File, how: libc::c_int, wait: Duration) -> io::Result<Held> {
    let end = Instant::now() + wait;
    loop {
        // SAFETY: flock on an fd this function owns.
        if unsafe { libc::flock(f.as_raw_fd(), how | libc::LOCK_NB) } == 0 {
            return Ok(Held(f));
        }
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(libc::EWOULDBLOCK) && e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
        if Instant::now() >= end {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A lock, held. Released by LOCK_UN before the close: a child forked from another thread
/// keeps the fd until it execs, and the close alone would not (#1028).
#[must_use = "the lock is released when Held drops"]
pub(crate) struct Held(File);

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: flock on an fd this guard owns.
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

/// The stored form: strict, so anything else reads as no value.
fn parse(body: &str) -> Option<(Value, Revision)> {
    let mut lines = body.strip_suffix('\n')?.split('\n');
    let (head, rev, json) = (lines.next()?, lines.next()?, lines.next()?);
    if head != HEAD || lines.next().is_some() {
        return None;
    }
    // Digits only: u64's parse takes a leading '+'.
    let rev = rev
        .strip_prefix("rev ")
        .filter(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit()))?;
    let rev = rev.parse().ok().filter(|r| *r > 0)?;
    Some((serde_json::from_str(json).ok()?, Revision(rev)))
}

fn render(value: &Value, rev: Revision) -> String {
    format!("{HEAD}\nrev {}\n{value}\n", rev.0)
}

/// `path` open for reading, and what it is, for a reader that takes no link (#1669).
/// O_NOFOLLOW refuses a symlink with ELOOP, and O_NONBLOCK opens a FIFO without waiting for a
/// writer. So the caller checks that it is a regular file, and caps what it reads.
pub(crate) fn open_unfollowed(path: &Path) -> io::Result<(File, Metadata)> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let m = f.metadata()?;
    Ok((f, m))
}

/// A small regular file only.
fn read_entry(path: &Path) -> Option<(Value, Revision)> {
    let (f, m) = open_unfollowed(path).ok()?;
    if !m.is_file() || m.len() > FILE_MAX {
        return None;
    }
    let mut body = String::new();
    f.take(FILE_MAX).read_to_string(&mut body).ok()?;
    parse(&body)
}

/// One pass over the folder: each key under `prefix` whose revision differs
/// from the one last sent. `false` once the receiver is gone.
fn scan(root: &Path, prefix: &Key, sent: &mut std::collections::HashMap<Key, Revision>, tx: &mpsc::Sender<Update>) -> bool {
    let Ok(dir) = std::fs::read_dir(root) else { return true };
    for entry in dir.flatten() {
        let Some(key) = entry.file_name().to_str().and_then(|n| Key::new(n).ok()) else {
            continue;
        };
        if !key.is_under(prefix) {
            continue;
        }
        let Some((value, revision)) = read_entry(&entry.path()) else {
            continue;
        };
        if sent.get(&key) == Some(&revision) {
            continue;
        }
        sent.insert(key.clone(), revision);
        if tx.send(Update { key, value, revision }).is_err() {
            return false;
        }
    }
    true
}

impl Store for LocalStore {
    fn get(&self, key: &Key) -> Option<(Value, Revision)> {
        read_entry(&self.path(key))
    }

    fn put_if_revision(&self, key: &Key, value: &Value, expected: Option<Revision>) -> Result<Revision, PutError> {
        own_leaf(&self.root, euid()).map_err(PutError::Refused)?;
        let (lock, lock_path) = self.lock(key)?;
        let current = read_entry(&self.path(key)).map(|(_, r)| r);
        if current != expected {
            return Err(PutError::Conflict { current });
        }
        // Past the last revision written too: a value that reads as none must not
        // hand its revision to a new one, or a writer holding the old one wins.
        let base = current.map_or(0, |r| r.0).max(last_written(&lock.0));
        let next = base.checked_add(1).map(Revision);
        let next = next.ok_or_else(|| at(&self.path(key))(io::Error::other("revision at u64::MAX")))?;
        let text = render(value, next);
        if text.len() as u64 > FILE_MAX {
            return Err(PutError::TooLarge);
        }
        // Before the rename, so the lock never holds less than the file.
        record_written(&lock.0, next).map_err(at(&lock_path))?;
        self.replace(key, &text)?;
        Ok(next)
    }

    /// Polls: reads every key under `prefix` each poll (250 ms)
    /// and sends one whose revision changed. The first batch is read before
    /// this returns. No history, no order across keys, no deletes.
    fn watch(&self, prefix: &Key) -> Watch {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let mut sent = std::collections::HashMap::new();
        scan(&self.root, prefix, &mut sent, &tx);
        let (root, prefix, poll, flag) = (self.root.clone(), prefix.clone(), self.poll, stop.clone());
        std::thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) {
                std::thread::sleep(poll);
                if !scan(&root, &prefix, &mut sent, &tx) {
                    break;
                }
            }
        });
        Watch::new(rx, stop)
    }
}
