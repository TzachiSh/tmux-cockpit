//! The only file writes of a hook verb: the [`Op`]s of [`super::plan`], each in its folder of the
//! hook's own. A write that cannot happen is skipped, silently, as a hook's must be: the next
//! event writes again. A create is not ([`Op::Create`], a /clear's link, #2676): no later event
//! makes it, as the same call saves the new session id, so [`apply`] gives its failure back for the
//! verb's error. A folder is held to the store's private-folder rule
//! ([`crate::store::own_leaf`]): one made is 0700, and one found that is a link, another user's
//! or open to others gets no write, remove or sweep (#1921). Each file is 0600 whatever the
//! umask, a link at a log name gets no write, and a rename replaces a link at the `.live` name, or
//! at the `.1` name a capped file moves to, rather than write through it.
use super::plan::{Dir, Op};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::{Duration, SystemTime};

/// `ops` in order, each in its folder under `root`, the state folder's `tmux-cockpit/`, and the
/// line of each create that failed.
pub fn apply(root: &Path, ops: &[Op]) -> Vec<String> {
    let mut unmade = Vec::new();
    for op in ops {
        match op {
            Op::Append { dir, name, line } => {
                let _ = append(&root.join(dir.name()), name, line, dir.cap());
            }
            Op::Replace { dir, name, text } => {
                let _ = replace(&root.join(dir.name()), name, text);
            }
            Op::Remove { dir, names } => {
                let d = root.join(dir.name());
                if private(&d) {
                    for n in names {
                        let _ = fs::remove_file(d.join(n));
                    }
                }
            }
            Op::Sweep { dir, before } => {
                let d = root.join(dir.name());
                if private(&d) {
                    sweep(&d, *dir, *before);
                }
            }
            Op::Mail { now } => crate::msg::sweep(root, *now),
            Op::Closed { session, pane } => {
                let done = crate::msg::closed(root, session, pane.as_deref());
                unmade.extend(done.err().map(|why| format!("no agent hears that this one was closed: {why}")));
            }
            Op::Create { dir, name, text } => {
                if let Err(why) = create(&root.join(dir.name()), name, text) {
                    unmade.push(format!("cannot make {}/{name}: {why}", dir.name()));
                }
            }
        }
    }
    unmade
}

/// `dir` is there and private ([`crate::store::present_dir`]): a remove or a sweep acts only in
/// such a folder (#1921).
fn private(dir: &Path) -> bool {
    matches!(crate::store::present_dir(dir, crate::store::euid()), Ok(true))
}

/// `dir` made 0700 with its missing parents, or found private ([`crate::store::own_leaf`]): true
/// when a write may go in it. A refusal is skipped as any write that cannot happen is (#1921).
fn made(dir: &Path) -> bool {
    crate::store::own_leaf(dir, crate::store::euid()).is_ok()
}

/// One write: under PIPE_BUF a row lands whole beside another hook's. In a folder with a `cap`
/// ([`Dir::cap`]), a file past it first moves to its name with `.1` added, by tui.log's rotation
/// ([`crate::data::roll`]), and the row starts a new file through the same open.
fn append(dir: &Path, name: &str, line: &str, cap: Option<u64>) -> io::Result<()> {
    if !made(dir) {
        return Ok(());
    }
    let path = dir.join(name);
    let open = || {
        OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)
    };
    let f = open()?;
    let mut f = match cap {
        Some(cap) => crate::data::roll(f, &path, cap, open),
        None => f,
    };
    f.write_all(line.as_bytes())
}

/// Written to `.<name>.<pid>`, created new, then renamed over `name`: a reader sees the old
/// text or the new, never half of one. A temp that is not renamed is removed.
fn replace(dir: &Path, name: &str, text: &str) -> io::Result<()> {
    if !made(dir) {
        return Ok(());
    }
    let tmp = dir.join(format!(".{name}.{}", std::process::id()));
    let r = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .and_then(|()| fs::rename(&tmp, dir.join(name)));
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r
}

/// `text` as the new file `name`, by the store's one create ([`crate::store::create_file`]):
/// link(2) makes it only where nothing is, a link included, so a reader sees the whole text or no
/// file, and a name there already stays as it is (#2676). A folder the store refuses, or a write
/// that fails, is the error's line.
fn create(dir: &Path, name: &str, text: &str) -> Result<(), String> {
    crate::store::own_leaf(dir, crate::store::euid())?;
    let tmp = dir.join(format!(".{name}.{}.new", std::process::id()));
    let made = crate::store::create_file(dir, &tmp, &dir.join(name), text.as_bytes());
    made.map(|_| ())
        .map_err(|(p, e)| format!("cannot write {}: {e}", crate::store::shown(&p)))
}

/// The files of `d`, the folder of `dir`, that [`Dir::swept`] takes, last written before
/// `before`. Regular files only: a link is no hook file.
fn sweep(d: &Path, dir: Dir, before: u64) {
    let Ok(rd) = fs::read_dir(d) else { return };
    let cut = SystemTime::UNIX_EPOCH + Duration::from_secs(before);
    for e in rd.flatten() {
        if dir.swept(e.file_name().as_bytes())
            && e.file_type().is_ok_and(|t| t.is_file())
            && e.metadata().and_then(|m| m.modified()).is_ok_and(|m| m < cut)
        {
            let _ = fs::remove_file(e.path());
        }
    }
}

#[cfg(test)]
pub(in crate::hook) mod tests {
    use super::*;
    use std::fs::{File, FileTimes};
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::PathBuf;

    /// A scratch dir, removed when the test ends.
    pub(in crate::hook) struct Fix(pub(in crate::hook) PathBuf);

    impl Drop for Fix {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    pub(in crate::hook) fn fixture(name: &str) -> Fix {
        let d = std::env::temp_dir().join(format!("cockpit-hook-apply-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Fix(d)
    }

    /// `p` and its parents made, then set 0700: a private folder, as the hook makes it (#1921).
    pub(in crate::hook) fn own(p: &Path) {
        fs::create_dir_all(p).unwrap();
        fs::set_permissions(p, fs::Permissions::from_mode(0o700)).unwrap();
    }

    /// An empty file at `p`, last written `days` before `now`.
    pub(in crate::hook) fn aged(p: &Path, now: u64, days: u64) {
        fs::write(p, "").unwrap();
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(now - days * 24 * 3600);
        File::options()
            .write(true)
            .open(p)
            .unwrap()
            .set_times(FileTimes::new().set_modified(at))
            .unwrap();
    }

    #[test]
    fn a_remove_takes_its_files_and_neither_it_nor_the_sweep_follows_a_link_to_the_folder() {
        let f = fixture("remove");
        own(&f.0.join("writes"));
        fs::write(f.0.join("writes/s1"), "").unwrap();
        fs::write(f.0.join("writes/s2"), "").unwrap();
        apply(
            &f.0,
            &[Op::Remove {
                dir: Dir::Writes,
                names: vec!["s1".into()],
            }],
        );
        assert_eq!(fs::read_dir(f.0.join("writes")).unwrap().count(), 1);
        let linked = f.0.join("linked");
        fs::create_dir_all(linked.join("target")).unwrap();
        fs::write(linked.join("target/s2"), "").unwrap();
        let now = 1_793_700_000;
        aged(&linked.join("target/old"), now, 9);
        symlink(linked.join("target"), linked.join("writes")).unwrap();
        apply(
            &linked,
            &[
                Op::Remove {
                    dir: Dir::Writes,
                    names: vec!["s2".into()],
                },
                Op::Sweep {
                    dir: Dir::Writes,
                    before: now - 7 * 24 * 3600,
                },
            ],
        );
        assert!(linked.join("target/s2").exists() && linked.join("target/old").exists());
    }
}
