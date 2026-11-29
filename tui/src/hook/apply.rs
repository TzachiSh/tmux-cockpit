//! The only file IO of a hook verb: the [`Op`]s of [`super::plan`], in the subagent log's dir. A
//! write that cannot happen is skipped, silently, as a hook's must be: the next event writes
//! again. The dir is 0700 and each file 0600 whatever the umask, and no link is followed: a
//! link at the dir or at a log name gets no write, and the rename replaces a link at the
//! `.live` name rather than write through it.
use super::plan::Op;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;
use std::time::{Duration, SystemTime};

/// `ops` in order, in `dir`.
pub fn apply(dir: &Path, ops: &[Op]) {
    for op in ops {
        match op {
            Op::Append { name, line } => {
                let _ = append(dir, name, line);
            }
            Op::Replace { name, text } => {
                let _ = replace(dir, name, text);
            }
            Op::Remove { names } if real_dir(dir) => {
                for n in names {
                    let _ = fs::remove_file(dir.join(n));
                }
            }
            Op::Sweep { before } if real_dir(dir) => sweep(dir, *before),
            Op::Remove { .. } | Op::Sweep { .. } => {}
        }
    }
}

/// `dir` is a directory, not a link to one.
fn real_dir(dir: &Path) -> bool {
    fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir())
}

/// `dir` made, its missing parents too, 0700: true when it is then a directory of its own.
fn made(dir: &Path) -> bool {
    match fs::symlink_metadata(dir) {
        Ok(m) => m.is_dir(),
        Err(_) => DirBuilder::new().recursive(true).mode(0o700).create(dir).is_ok() && real_dir(dir),
    }
}

/// One write: under PIPE_BUF a row lands whole beside another hook's.
fn append(dir: &Path, name: &str, line: &str) -> io::Result<()> {
    if !made(dir) {
        return Ok(());
    }
    OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(dir.join(name))?
        .write_all(line.as_bytes())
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

/// The hook files, `*.log`, `*.live` and a temp's `.*.live.*`, last written before `before`.
/// Regular files only: a link is no hook file.
fn sweep(dir: &Path, before: u64) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let cut = SystemTime::UNIX_EPOCH + Duration::from_secs(before);
    for e in rd.flatten() {
        let name = e.file_name();
        let n = name.as_bytes();
        let hooks =
            n.ends_with(b".log") || n.ends_with(b".live") || n.strip_prefix(b".").is_some_and(|r| r.windows(6).any(|w| w == b".live."));
        if hooks && e.file_type().is_ok_and(|t| t.is_file()) && e.metadata().and_then(|m| m.modified()).is_ok_and(|m| m < cut) {
            let _ = fs::remove_file(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{File, FileTimes};
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::PathBuf;

    /// A scratch dir, removed when the test ends.
    struct Fix(PathBuf);

    impl Drop for Fix {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn fixture(name: &str) -> Fix {
        let d = std::env::temp_dir().join(format!("cockpit-hook-apply-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Fix(d)
    }

    fn mode(p: &Path) -> u32 {
        fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    fn row(name: &str, line: &str) -> Op {
        Op::Append {
            name: name.into(),
            line: line.into(),
        }
    }

    #[test]
    fn an_append_makes_a_0700_dir_and_a_0600_log() {
        let f = fixture("modes");
        let dir = f.0.join("state/tmux-cockpit/subs");
        apply(&dir, &[row("s.log", "1\tstart\ta1\n"), row("s.log", "2\tstop\ta1\n")]);
        assert_eq!(fs::read_to_string(dir.join("s.log")).unwrap(), "1\tstart\ta1\n2\tstop\ta1\n");
        assert_eq!((mode(&dir), mode(&dir.join("s.log"))), (0o700, 0o600));
    }

    #[test]
    fn no_write_goes_through_a_link() {
        let f = fixture("links");
        let victim = f.0.join("victim");
        fs::write(&victim, "keep").unwrap();
        let dir = f.0.join("subs");
        fs::create_dir(&dir).unwrap();
        symlink(&victim, dir.join("s.log")).unwrap();
        apply(&dir, &[row("s.log", "1\tstart\ta1\n")]);
        assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
        let linked = f.0.join("linked");
        symlink(f.0.join("target"), &linked).unwrap();
        fs::create_dir(f.0.join("target")).unwrap();
        apply(&linked, &[row("t.log", "1\tstart\ta1\n")]);
        assert!(!f.0.join("target/t.log").exists());
    }

    #[test]
    fn a_replace_renames_over_a_link_and_leaves_no_temp() {
        let f = fixture("replace");
        let target = f.0.join("target");
        fs::write(&target, "keep").unwrap();
        let dir = f.0.join("subs");
        fs::create_dir(&dir).unwrap();
        symlink(&target, dir.join("s.live")).unwrap();
        let text = "1\ta1\n".to_string();
        apply(
            &dir,
            &[Op::Replace {
                name: "s.live".into(),
                text,
            }],
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "keep");
        assert_eq!(fs::read_to_string(dir.join("s.live")).unwrap(), "1\ta1\n");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }

    #[test]
    fn the_sweep_takes_old_hook_files_only() {
        let f = fixture("sweep");
        let now = 1_793_700_000;
        for (name, age) in [("old.log", 9), ("old.live", 9), (".s.live.42", 9), ("old.keep", 9), ("new.log", 5)] {
            let p = f.0.join(name);
            fs::write(&p, "").unwrap();
            let at = SystemTime::UNIX_EPOCH + Duration::from_secs(now - age * 24 * 3600);
            File::options()
                .write(true)
                .open(&p)
                .unwrap()
                .set_times(FileTimes::new().set_modified(at))
                .unwrap();
        }
        apply(
            &f.0,
            &[Op::Sweep {
                before: now - 7 * 24 * 3600,
            }],
        );
        let mut left: Vec<String> = fs::read_dir(&f.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["new.log", "old.keep"]);
    }
}
