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

    fn mode(p: &Path) -> u32 {
        fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    fn row(name: &str, line: &str) -> Op {
        Op::Append {
            dir: Dir::Subs,
            name: name.into(),
            line: line.into(),
        }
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
    fn an_append_makes_a_0700_dir_and_a_0600_log() {
        let f = fixture("modes");
        let root = f.0.join("state/tmux-cockpit");
        apply(&root, &[row("s.log", "1\tstart\ta1\n"), row("s.log", "2\tstop\ta1\n")]);
        let dir = root.join("subs");
        assert_eq!(fs::read_to_string(dir.join("s.log")).unwrap(), "1\tstart\ta1\n2\tstop\ta1\n");
        assert_eq!((mode(&root), mode(&dir), mode(&dir.join("s.log"))), (0o700, 0o700, 0o600));
    }

    #[test]
    fn no_write_goes_through_a_link() {
        let f = fixture("links");
        let victim = f.0.join("victim");
        fs::write(&victim, "keep").unwrap();
        own(&f.0.join("subs"));
        symlink(&victim, f.0.join("subs/s.log")).unwrap();
        apply(&f.0, &[row("s.log", "1\tstart\ta1\n")]);
        assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
        let linked = f.0.join("linked");
        fs::create_dir_all(linked.join("target")).unwrap();
        symlink(linked.join("target"), linked.join("subs")).unwrap();
        apply(&linked, &[row("t.log", "1\tstart\ta1\n")]);
        assert!(!linked.join("target/t.log").exists());
    }

    #[test]
    fn a_replace_renames_over_a_link_and_leaves_no_temp() {
        let f = fixture("replace");
        let target = f.0.join("target");
        fs::write(&target, "keep").unwrap();
        let dir = f.0.join("subs");
        own(&dir);
        symlink(&target, dir.join("s.live")).unwrap();
        let text = "1\ta1\n".to_string();
        apply(
            &f.0,
            &[Op::Replace {
                dir: Dir::Subs,
                name: "s.live".into(),
                text,
            }],
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "keep");
        assert_eq!(fs::read_to_string(dir.join("s.live")).unwrap(), "1\ta1\n");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }

    #[test]
    fn the_sweep_takes_old_hook_files_in_subs_and_old_lists_in_writes() {
        let f = fixture("sweep");
        let now = 1_793_700_000;
        own(&f.0.join("subs"));
        own(&f.0.join("writes"));
        for (name, days) in [("old.log", 9), ("old.live", 9), (".s.live.42", 9), ("old.keep", 9), ("new.log", 5)] {
            aged(&f.0.join("subs").join(name), now, days);
        }
        for (name, days) in [("old", 9), ("s1", 5)] {
            aged(&f.0.join("writes").join(name), now, days);
        }
        let before = now - 7 * 24 * 3600;
        apply(
            &f.0,
            &[Op::Sweep { dir: Dir::Subs, before }, Op::Sweep { dir: Dir::Writes, before }],
        );
        let left = |d: &str| {
            let mut v: Vec<String> = fs::read_dir(f.0.join(d))
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            v.sort();
            v
        };
        assert_eq!(
            (left("subs"), left("writes")),
            (vec!["new.log".to_string(), "old.keep".to_string()], vec!["s1".to_string()])
        );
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

    /// #1921: a hook folder found open to others is refused as `store::own_leaf` refuses it: an
    /// append and a replace write nothing in it, and its mode is left as it is.
    #[test]
    fn a_folder_open_to_others_gets_no_write() {
        let f = fixture("wide");
        let dir = f.0.join("subs");
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        let live = Op::Replace {
            dir: Dir::Subs,
            name: "s.live".into(),
            text: "1\ta1\n".into(),
        };
        apply(&f.0, &[row("s.log", "1\tstart\ta1\n"), live]);
        assert_eq!((mode(&dir), fs::read_dir(&dir).unwrap().count()), (0o755, 0));
    }

    /// #2119: a trace file past `LOG_CAP` moves to `.1`, over a link there rather than through it,
    /// and the line starts a new 0600 file. A `subs/` log has no cap, so the line is appended.
    #[test]
    fn only_a_trace_file_past_1_mib_moves_to_dot_1() {
        let f = fixture("cap");
        let full = "x".repeat(crate::data::LOG_CAP as usize + 1);
        fs::write(f.0.join("victim"), "keep").unwrap();
        for (dir, name) in [("trace", "s.jsonl"), ("subs", "s.log")] {
            own(&f.0.join(dir));
            fs::write(f.0.join(dir).join(name), &full).unwrap();
        }
        symlink(f.0.join("victim"), f.0.join("trace/s.jsonl.1")).unwrap();
        let row = |dir, name: &str| Op::Append {
            dir,
            name: name.into(),
            line: "new\n".into(),
        };
        apply(&f.0, &[row(Dir::Trace, "s.jsonl"), row(Dir::Subs, "s.log")]);
        let text = |p: &str| fs::read_to_string(f.0.join(p)).unwrap();
        assert_eq!(text("victim"), "keep");
        assert!(
            fs::symlink_metadata(f.0.join("trace/s.jsonl.1")).unwrap().is_file(),
            "the link is replaced"
        );
        assert!(text("trace/s.jsonl.1") == full, "the full file moved to .1");
        assert_eq!(
            (text("trace/s.jsonl"), mode(&f.0.join("trace/s.jsonl"))),
            ("new\n".to_string(), 0o600)
        );
        assert!(text("subs/s.log") == format!("{full}new\n"), "the subs log grew");
        assert!(!f.0.join("subs/s.log.1").exists());
    }

    /// #1921: a hook folder found open to others is neither removed from nor swept.
    #[test]
    fn a_folder_open_to_others_is_neither_removed_from_nor_swept() {
        let f = fixture("wide-sweep");
        let now = 1_793_700_000;
        let dir = f.0.join("writes");
        fs::create_dir(&dir).unwrap();
        aged(&dir.join("old"), now, 9);
        fs::write(dir.join("s1"), "").unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        let remove = Op::Remove {
            dir: Dir::Writes,
            names: vec!["s1".into()],
        };
        let sweep = Op::Sweep {
            dir: Dir::Writes,
            before: now - 7 * 24 * 3600,
        };
        apply(&f.0, &[remove, sweep]);
        assert!(dir.join("s1").exists() && dir.join("old").exists(), "nothing taken");
    }
}
