//! The board's diff count (`tree_stat`, `cockpit-tui diffstat`) against a repo
//! whose gitlinks carry their own config (#428), and the real index it must
//! never rewrite. Each test makes its own temp repos.
mod fake;

use cockpit_tui::data::gitsafe::{Stat, copy_index, sweep_stale, tree_stat, tree_stat_with};
use std::ffi::{OsStr, OsString};
use std::io::{self, ErrorKind};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

struct Repo(PathBuf);

impl Repo {
    fn new(tag: &str) -> Repo {
        let name = format!("cockpit-gitsafe-sub-{tag}-{}", std::process::id());
        let d = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let r = Repo(d);
        r.git(&["init", "-q", "-b", "main"]);
        r
    }

    /// A plain temp dir, no repo in it.
    fn plain(tag: &str) -> Repo {
        let name = format!("cockpit-gitsafe-sub-{tag}-{}", std::process::id());
        let d = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Repo(d)
    }

    fn dir(&self) -> String {
        self.0.display().to_string()
    }

    fn git<S: AsRef<OsStr> + std::fmt::Debug>(&self, args: &[S]) -> String {
        let o = Command::new("git")
            .arg("-C")
            .arg(&self.0)
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }

    fn write(&self, name: impl AsRef<Path>, body: &str) {
        let p = self.0.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }

    /// An hour ahead: same bytes, a stat the index no longer matches.
    fn stat_dirty(&self, name: impl AsRef<Path>) {
        let f = std::fs::File::options().write(true).open(self.0.join(name)).unwrap();
        f.set_modified(SystemTime::now() + Duration::from_secs(3600)).unwrap();
    }

    /// A shell line run in the repo, with git kept off the user's config.
    fn sh(&self, line: &str) {
        let o = Command::new("sh")
            .args(["-c", line])
            .current_dir(&self.0)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(o.status.success(), "{line}: {}", String::from_utf8_lossy(&o.stderr));
    }

    fn commit(&self, name: &str, body: &str, msg: &str) {
        self.write(name, body);
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    fn stat(&self) -> Option<(u64, u64, u64, String)> {
        tree_stat(&self.dir(), &self.0.join(".git").display().to_string()).ok()
    }

    /// The marker a planted clean filter touches.
    fn marker(&self) -> PathBuf {
        self.0.join("ran")
    }

    /// A clean filter in the git dir `gd` (relative to the repo) for every path,
    /// touched stat-dirty under `file`, and proven live: plain status runs it.
    fn plant(&self, gd: &Path, file: &Path) {
        let cfg = self.0.join(gd).join("config");
        let cmd = format!("touch {}; cat", self.marker().display());
        let set = [
            "config".as_ref(),
            "-f".as_ref(),
            cfg.as_os_str(),
            "filter.mark.clean".as_ref(),
            cmd.as_ref(),
        ];
        self.git(&set);
        self.write(gd.join("info/attributes"), "* filter=mark\n");
        self.stat_dirty(file);
        self.git(&["status", "--porcelain"]);
        assert!(self.marker().exists(), "the plant never fired, so this proves nothing");
        std::fs::remove_file(self.marker()).unwrap();
        self.stat_dirty(file);
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A superproject with `sub` registered as a submodule of a one-commit repo.
fn with_submodule(tag: &str) -> (Repo, Repo) {
    let sub = Repo::new(&format!("{tag}-inner"));
    sub.commit("f.txt", "x\n", "sub first");
    let r = Repo::new(tag);
    r.commit("a.txt", "a\n", "first");
    r.git(&["-c", "protocol.file.allow=always", "submodule", "add", "-q", &sub.dir(), "sub"]);
    r.git(&["commit", "-q", "-m", "add sub"]);
    (r, sub)
}

#[test]
fn a_submodules_own_clean_filter_never_runs() {
    let (r, _sub) = with_submodule("registered");
    r.plant(Path::new(".git/modules/sub"), Path::new("sub/f.txt"));
    assert_eq!(r.stat(), Some((0, 0, 0, "clean".into())));
    assert!(!r.marker().exists(), "the submodule's clean filter ran");
}

/// A repo `git add`ed at `name` (a gitlink with no .gitmodules entry), its own
/// clean filter planted: tree_stat never runs it.
fn embedded_filter_never_runs(tag: &str, name: &OsStr) {
    let r = Repo::new(tag);
    r.commit("a.txt", "a\n", "first");
    let emb = Repo(r.0.join(name));
    std::fs::create_dir(&emb.0).unwrap();
    emb.git(&["init", "-q", "-b", "main"]);
    emb.commit("e.txt", "e\n", "emb first");
    r.git(&["add".as_ref(), name]);
    r.git(&["commit", "-q", "-m", "add emb"]);
    r.plant(&Path::new(name).join(".git"), &Path::new(name).join("e.txt"));
    assert_eq!(r.stat(), Some((0, 0, 0, "clean".into())));
    assert!(!r.marker().exists(), "the embedded repo's clean filter ran");
}

#[test]
fn an_added_embedded_repos_own_clean_filter_never_runs() {
    embedded_filter_never_runs("embedded", OsStr::new("emb"));
}

/// Read as lossy UTF-8, `\xff` would turn into U+FFFD and the exclude miss it.
#[test]
fn a_gitlink_at_a_non_utf8_path_never_runs_its_clean_filter() {
    embedded_filter_never_runs("nonutf8", OsStr::from_bytes(b"bad\xffname"));
}

/// prefix r counts a moved submodule pointer as `1 1 sub`: so does the board.
#[test]
fn a_submodule_pointer_bump_is_counted() {
    let (r, _sub) = with_submodule("bump");
    r.write("sub/g.txt", "y\n");
    r.git(&["-C", "sub", "add", "g.txt"]);
    r.git(&["-C", "sub", "commit", "-q", "-m", "bump"]);
    assert_eq!(r.stat(), Some((1, 1, 0, "+1 -1".into())));
}

#[test]
fn the_superprojects_own_change_is_still_counted_beside_a_submodule() {
    let (r, _sub) = with_submodule("counted");
    r.write("a.txt", "b\n");
    r.write("n.txt", "n\n");
    r.write("sub/f.txt", "y\n");
    // #454: n.txt is untracked: `?1 new`, its line not in `+1`
    assert_eq!(r.stat(), Some((1, 1, 1, "+1 -1  ?1 new".into())));
}

#[test]
fn a_stat_dirty_file_never_makes_tree_stat_rewrite_the_index() {
    let r = Repo::new("index");
    r.commit("a.txt", "a\n", "first");
    r.stat_dirty("a.txt");
    let idx = |r: &Repo| {
        let m = std::fs::metadata(r.0.join(".git/index")).unwrap();
        (m.ino(), m.mtime())
    };
    let before = idx(&r);
    assert_eq!(r.stat(), Some((0, 0, 0, "clean".into())));
    assert_eq!(idx(&r), before, "the index was rewritten");
}

/// What [`stat_writing`] saw: the result, the scratch dir, whether the filter ran.
type Seen = (Option<Stat>, PathBuf, bool);

/// tree_stat on a repo with a planted submodule filter and one untracked file,
/// whose pathspec file `write` writes, handed a path inside the scan's scratch dir.
fn stat_writing(tag: &str, write: impl Fn(&Path, &[u8]) -> io::Result<()>) -> Seen {
    let (r, _sub) = with_submodule(tag);
    r.plant(Path::new(".git/modules/sub"), Path::new("sub/f.txt"));
    r.write("n.txt", "n\n");
    let seen = std::cell::RefCell::new(PathBuf::new());
    let rec = |p: &Path, b: &[u8]| {
        *seen.borrow_mut() = p.parent().unwrap().to_path_buf();
        write(p, b)
    };
    let gd = r.0.join(".git").display().to_string();
    let got = catch_unwind(AssertUnwindSafe(|| {
        tree_stat_with(&r.dir(), &gd, cockpit_tui::data::gitsafe::SCAN_WAIT, &rec)
    }));
    (
        got.map(Result::ok).unwrap_or(Some((9, 9, 9, "panicked".into()))),
        seen.take(),
        r.marker().exists(),
    )
}

fn real_write(p: &Path, b: &[u8]) -> io::Result<()> {
    std::fs::write(p, b)
}

/// A disk that fills mid-write: the file is there, empty.
fn no_space(p: &Path, _: &[u8]) -> io::Result<()> {
    std::fs::File::create(p)?;
    Err(ErrorKind::StorageFull.into())
}

/// The untracked paths reach add only through their file: when that one write
/// fails (the index copy beside it did not), tree_stat fails rather than run the
/// add bare.
#[test]
fn no_room_for_the_pathspec_file_is_a_failure_and_runs_nothing() {
    let (got, dir, ran) = stat_writing("nofile", no_space);
    assert_eq!((got, dir.as_os_str().is_empty(), ran), (None, false, false));
}

#[test]
fn the_scratch_dir_is_private_to_the_user() {
    let mode = std::cell::Cell::new(0);
    stat_writing("mode", |p, b| {
        mode.set(std::fs::metadata(p.parent().unwrap())?.mode() & 0o777);
        real_write(p, b)
    });
    assert_eq!(format!("{:o}", mode.get()), "700");
}

#[test]
fn the_scratch_dir_is_gone_after_a_normal_return() {
    let (got, dir, ran) = stat_writing("normal", real_write);
    assert_eq!((got, ran), (Some((0, 0, 1, "+0 -0  ?1 new".into())), false));
    assert!(dir.is_absolute() && !dir.exists(), "{dir:?} left behind");
}

#[test]
fn the_scratch_dir_is_gone_after_an_early_return() {
    let (got, dir, _) = stat_writing("early", no_space);
    assert_eq!(got, None);
    assert!(dir.is_absolute() && !dir.exists(), "{dir:?} left behind");
}

#[test]
fn the_scratch_dir_is_gone_after_a_panic() {
    let (got, dir, _) = stat_writing("panic", |_, _| panic!("a planted panic"));
    assert_eq!(got, Some((9, 9, 9, "panicked".into())));
    assert!(dir.is_absolute() && !dir.exists(), "{dir:?} left behind");
}

/// `p`'s mtime, `secs` from now (negative is the past); a dir too.
fn age(p: &Path, secs: i64) {
    let t = if secs < 0 {
        SystemTime::now() - Duration::from_secs(secs.unsigned_abs())
    } else {
        SystemTime::now() + Duration::from_secs(secs as u64)
    };
    std::fs::File::open(p).unwrap().set_modified(t).unwrap();
}

/// Age alone says stale, past an hour: whatever pid a name holds, a fresh entry
/// stays and an old one goes. The rest, a symlink matching the pattern
/// included, stays as it was.
#[test]
fn the_sweep_takes_only_what_is_old() {
    let tmp = Repo::plain("sweep");
    let bin = Repo::plain("sweep-victim");
    let victim = bin.0.join("victim");
    std::fs::create_dir(&victim).unwrap();
    std::fs::write(victim.join("f"), "keep").unwrap();
    age(&victim, -7200);
    let (h2, now, ahead) = (-7200, 0, 7200);
    // (row, name, a dir or a file or a symlink to the old victim, mtime, swept)
    let rows = [
        ("a fresh scratch dir", "cockpit-tui-idx.1.00c0ffee00c0ffee", 'd', now, false),
        ("a fresh old-style index copy", "cockpit-tui-idx.99999.0", 'f', now, false),
        ("one dated ahead", "cockpit-tui-idx.7.ab", 'd', ahead, false),
        ("an old scratch dir", "cockpit-tui-idx.1.00c0ffee00c0fff0", 'd', h2, true),
        ("an old index copy", "cockpit-tui-idx.99999.3", 'f', h2, true),
        ("an old excludes file", "cockpit-tui-ps.99999.3", 'f', h2, true),
        ("an old one past u32", "cockpit-tui-idx.99999999999.1", 'f', h2, true),
        ("a symlink to an old dir", "cockpit-tui-idx.99999.4", 'l', now, false),
        ("a tail that is not hex", "cockpit-tui-idx.99999.zz", 'f', h2, false),
        ("no tail", "cockpit-tui-idx.99999.", 'f', h2, false),
        ("no pid", "cockpit-tui-idx..1", 'f', h2, false),
        ("another prefix", "cockpit-tui-idxx.99999.1", 'f', h2, false),
    ];
    for (_, name, kind, secs, _) in rows {
        let p = tmp.0.join(name);
        match kind {
            'd' => {
                std::fs::create_dir(&p).unwrap();
                std::fs::write(p.join("index"), "i").unwrap();
            }
            'f' => std::fs::write(&p, "i").unwrap(),
            _ => std::os::unix::fs::symlink(&victim, &p).unwrap(),
        }
        if kind != 'l' {
            age(&p, secs);
        }
    }
    sweep_stale(&tmp.0);
    let wrong: Vec<&str> = rows
        .iter()
        .filter(|(_, name, _, _, swept)| tmp.0.join(name).symlink_metadata().is_ok() == *swept)
        .map(|(row, ..)| *row)
        .collect();
    assert_eq!(wrong, Vec::<&str>::new(), "rows the sweep got wrong");
    assert_eq!(std::fs::read_to_string(victim.join("f")).unwrap(), "keep");
}

/// The sweep says what it took, one record on stderr with the path in a field.
#[test]
fn the_sweep_names_what_it_removed_on_stderr() {
    let r = Repo::new("sweeplog");
    r.commit("a.txt", "a\n", "first");
    r.write("n.txt", "n\n"); // an untracked file, so the scan makes a scratch dir and sweeps
    let tmp = Repo::plain("sweeplog-tmp");
    let old = tmp.0.join("cockpit-tui-ps.12.0");
    std::fs::write(&old, "i").unwrap();
    age(&old, -7200);
    let o = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["diffstat", &r.dir()])
        .env("TMPDIR", &tmp.0)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    let paths: Vec<&str> = err.lines().filter_map(|l| l.split(" path=").nth(1)).collect();
    assert_eq!(paths, [format!("{old:?}")]);
}

/// The sweep runs when a scan makes its scratch dir: a clean repo's scan makes
/// none, so a stale entry stays and stderr has no record. A scan beside an
/// untracked file sweeps it.
#[test]
fn only_a_scan_that_makes_a_scratch_dir_sweeps() {
    let r = Repo::new("sweepclean");
    r.commit("a.txt", "a\n", "first");
    let tmp = Repo::plain("sweepclean-tmp");
    let old = tmp.0.join("cockpit-tui-ps.12.0");
    std::fs::write(&old, "i").unwrap();
    age(&old, -7200);
    let run = || {
        let o = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
            .args(["diffstat", &r.dir()])
            .env("TMPDIR", &tmp.0)
            .output()
            .unwrap();
        String::from_utf8_lossy(&o.stderr).into_owned()
    };
    assert_eq!((run(), old.exists()), (String::new(), true), "a clean scan");
    r.write("n.txt", "n\n");
    let err = run();
    let paths: Vec<String> = err.lines().filter_map(|l| l.split(" path=").nth(1)).map(str::to_string).collect();
    assert_eq!((paths, old.exists()), (vec![format!("{old:?}")], false), "a scan beside n.txt");
}

/// #1575: every read here drops git's stderr. A diffstat on a repo whose index git cannot read
/// fails in git, and the run exits 1 with nothing on its own stderr.
#[test]
fn a_failed_git_read_prints_nothing_on_stderr() {
    let r = Repo::new("quiet");
    r.commit("a.txt", "a\n", "first");
    std::fs::write(r.0.join(".git/index"), "garbage").unwrap();
    let tmp = Repo::plain("quiet-tmp");
    let o = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["diffstat", &r.dir()])
        .env("TMPDIR", &tmp.0)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert_eq!((o.status.code(), err, o.stdout.len()), (Some(1), String::new(), 0));
}

/// The index copy is a new file: a symlink raced in at its name in the
/// scratch dir is refused, never written through.
#[test]
fn the_index_copy_never_writes_through_a_symlink() {
    let r = Repo::new("copyidx");
    r.commit("a.txt", "a\n", "first");
    let tmp = Repo::plain("copyidx-tmp");
    let victim = tmp.0.join("victim");
    std::fs::write(&victim, "keep\n").unwrap();
    let dst = tmp.0.join("index");
    std::os::unix::fs::symlink(&victim, &dst).unwrap();
    let copied = copy_index(&r.0.join(".git/index"), &dst);
    let after = std::fs::read(&victim).unwrap();
    assert!(
        after == b"keep\n",
        "written through a symlink: the victim holds {} bytes",
        after.len()
    );
    assert_eq!(copied.map_err(|e| e.kind()), Err(ErrorKind::AlreadyExists));
}

#[test]
fn the_sweep_of_a_missing_dir_does_nothing() {
    let none = format!("cockpit-gitsafe-sub-none-{}", std::process::id());
    sweep_stale(&std::env::temp_dir().join(none));
}

fn diffstat_in(r: &Repo, cwd: &Path, tmpdir: &Path) -> String {
    let o = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["diffstat", &r.dir()])
        .current_dir(cwd)
        .env("TMPDIR", tmpdir)
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// Before #435 the index copy and the excludes file sat at
/// `cockpit-tui-{idx,ps}.<pid>.<n>`. A symlink planted at each for the pid that
/// runs diffstat (exec keeps the shell's) is never written through.
#[test]
fn a_symlink_planted_at_a_predictable_name_is_never_written_through() {
    let (r, _sub) = with_submodule("plant");
    r.write("n.txt", "n\n"); // an untracked file, so the scan makes its scratch files
    let tmp = Repo::plain("plant-tmp");
    let victim = tmp.0.join("victim");
    std::fs::write(&victim, "keep\n").unwrap();
    let plant = r#"for n in 0 1 2 3; do for k in idx ps; do
        ln -s "$1" "$TMPDIR/cockpit-tui-$k.$$.$n" || exit 9; done; done
        exec "$2" diffstat "$3""#;
    let o = Command::new("sh")
        .args(["-c", plant, "sh"])
        .arg(&victim)
        .args([env!("CARGO_BIN_EXE_cockpit-tui"), &r.dir()])
        .env("TMPDIR", &tmp.0)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    let after = std::fs::read(&victim).unwrap();
    assert!(
        after == b"keep\n",
        "written through a symlink: the victim holds {} bytes",
        after.len()
    );
}

/// GIT_INDEX_FILE and --pathspec-from-file resolve against `-C root`, the
/// process's own writes against its cwd: a relative TMPDIR read `0 1 0 +0 -1`.
#[test]
fn a_relative_tmpdir_counts_what_an_absolute_one_does() {
    let r = Repo::new("reltmp");
    r.commit("a.txt", "a\n", "first");
    r.write("a.txt", "b\n");
    r.write("n.txt", "n\n");
    let cwd = Repo::plain("reltmp-cwd");
    std::fs::create_dir(cwd.0.join("t")).unwrap();
    // #454: tracked lines only, the untracked file `?1 new`
    let want = "1\t1\t1\t+1 -1  ?1 new\n";
    let got = [Path::new("t").to_path_buf(), cwd.0.join("t")].map(|t| diffstat_in(&r, &cwd.0, &t));
    assert_eq!(got, [want, want]);
}

/// `n` one-line files committed under `top/` behind eight 250-byte
/// components, so each path is ~2 KB and `n` of them pass ARG_MAX by 100 files.
fn past_arg_max(r: &Repo) -> usize {
    let deep: PathBuf = (b'a'..b'i').map(|c| String::from(c as char).repeat(250)).collect();
    let max = usize::try_from(unsafe { libc::sysconf(libc::_SC_ARG_MAX) }).unwrap();
    let n = max / deep.as_os_str().len() + 100;
    assert!(n < 10_000, "ARG_MAX {max}: too big to pass cheaply");
    let dir = r.0.join("top").join(&deep);
    std::fs::create_dir_all(&dir).unwrap();
    for i in 0..n {
        std::fs::write(dir.join(i.to_string()), format!("{i}\n")).unwrap();
    }
    r.git(&["add", "-A"]);
    r.git(&["commit", "-q", "-m", "big"]);
    n
}

/// #665: a plain `mv` of a tree whose old paths, one pathspec each, pass
/// ARG_MAX. On one command line the spawn failed and the stat was None.
#[test]
fn a_plain_mv_past_arg_max_counts_what_git_does() {
    let r = Repo::new("argmax");
    let n = past_arg_max(&r) as u64;
    std::fs::rename(r.0.join("top"), r.0.join("moved")).unwrap();
    let numstat = r.git(&["diff", "HEAD", "--numstat"]);
    let field = |l: &str| l.split('\t').nth(1).unwrap().parse::<u64>().unwrap();
    let del: u64 = numstat.lines().map(field).sum();
    let new = r.git(&["ls-files", "-o", "--exclude-standard"]).lines().count() as u64;
    assert_eq!((del, new), (n, n), "the reference: one line gone per file, each new");
    let s = r.stat().expect("a stat, not a failed spawn");
    assert_eq!((s.0, s.1, s.2), (0, del, new));
}

/// One status pass lists what the count's add and diff look at. Each case is built
/// with plain git on five committed files of 20 lines, and wants its count. An untracked
/// nested repo, with a commit or none, counts once in `?N new`, beside the parent's own
/// changes (#2402).
#[test]
fn a_status_listed_count_is_the_whole_tree_count() {
    let commit = "git -c user.name=t -c user.email=t@t commit -qam";
    let cases = [
        ("a plain mv", "mv f1.txt g1.txt".to_string(), Some("+0 -20  ?1 new")),
        (
            "a plain mv, then edited",
            "mv f1.txt g1.txt; echo m >> g1.txt".into(),
            Some("+0 -20  ?1 new"),
        ),
        ("rm --cached", "git rm -q --cached f2.txt".into(), Some("+0 -20  ?1 new")),
        ("a staged rename", "git mv f3.txt h3.txt".into(), Some("+0 -0")),
        (
            "a staged rename, then edited",
            "git mv f3.txt h3.txt; echo e >> h3.txt".into(),
            Some("+1 -0"),
        ),
        (
            "an agent's add -N",
            "printf 'x\\ny\\n' > ita.txt; git add -N ita.txt".into(),
            Some("+2 -0"),
        ),
        ("a staged new file", "echo n > n.txt; git add n.txt".into(), Some("+1 -0")),
        ("a staged delete", "git rm -q f5.txt".into(), Some("+0 -20")),
        (
            "a binary rewritten",
            format!("printf '\\0\\1' > b.bin; git add b.bin; {commit} b; printf '\\0\\3' > b.bin"),
            Some("+0 -0"),
        ),
        (
            "a nested repo with a commit",
            format!("git init -q nest; cd nest; echo z > z; git add z; {commit} z"),
            Some("+0 -0  ?1 new"),
        ),
        (
            "a nested repo with no commit",
            "git init -q nest; echo z > nest/z".into(),
            Some("+0 -0  ?1 new"),
        ),
        (
            "a gitlink taken out with rm --cached, its repo left in the tree",
            format!(
                "git init -q nest; cd nest; echo z > z; git add z; {commit} z; cd ..; git add nest; {commit} n; git rm -q --cached nest"
            ),
            Some("+0 -1  ?1 new"),
        ),
        (
            "a nested repo with no commit beside an edited file",
            "git init -q nest; echo z > nest/z; echo e >> f5.txt".into(),
            Some("+1 -0  ?1 new"),
        ),
        (
            "two untracked files in a new folder",
            "mkdir d; echo a > d/a; echo b > d/b".into(),
            Some("+0 -0  ?2 new"),
        ),
        (
            "a name with a space and a tab",
            "printf 'q\\n' > \"a b\tc.txt\"; echo e >> f5.txt".into(),
            Some("+1 -0  ?1 new"),
        ),
        (
            "an unmerged file",
            format!(
                "git checkout -q -b o; echo x >> f5.txt; {commit} o; git checkout -q main; echo y >> f5.txt; {commit} m; git -c user.name=t -c user.email=t@t merge -q o || true"
            ),
            Some("+4 -0"),
        ),
    ];
    let mut bad = vec![];
    for (i, (name, line, want)) in cases.iter().enumerate() {
        let r = Repo::new(&format!("parity{i}"));
        for f in 1..=5 {
            r.write(
                format!("f{f}.txt"),
                &(0..20).map(|j| format!("line {j} of f{f}\n")).collect::<String>(),
            );
        }
        r.git(&["add", "-A"]);
        r.git(&["commit", "-q", "-m", "five"]);
        r.sh(line);
        let got = r.stat().map(|s| s.3);
        if got.as_deref() != *want {
            bad.push(format!("{name}: {got:?}, want {want:?}"));
        }
    }
    assert_eq!(bad, Vec::<String>::new());
}

/// Past BIGCAP a changed or untracked file is never hashed by the diff, and the
/// count beside it is still the diff's.
#[test]
fn a_file_over_the_cap_stays_off_the_diff_list() {
    let r = Repo::new("bigcap");
    r.commit("core", "c\n", "first");
    r.commit("a.txt", "a\n", "second");
    for name in ["core", "huge"] {
        let f = std::fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(r.0.join(name))
            .unwrap();
        f.set_len(33 * 1024 * 1024).unwrap(); // sparse: no 33 MB lands on disk
    }
    r.write("a.txt", "a\nb\n");
    assert_eq!(r.stat(), Some((1, 0, 1, "+1 -0  ?1 new".into())));
}

/// The sharedindex.* names in the repo's .git, sorted.
fn shared(r: &Repo) -> Vec<OsString> {
    let mut n: Vec<_> = std::fs::read_dir(r.0.join(".git"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    n.retain(|n| n.to_string_lossy().starts_with("sharedindex."));
    n.sort();
    n
}

/// core.splitIndex in the repo's config and no untracked file: the count runs no
/// add, so it writes no shared index file into the real .git.
#[test]
fn a_split_index_repo_with_no_untracked_file_gets_no_shared_index_file() {
    let r = Repo::new("split");
    r.commit("a.txt", "a\n", "first");
    r.git(&["config", "core.splitIndex", "true"]);
    r.write("a.txt", "b\n");
    assert_eq!(shared(&r), Vec::<OsString>::new(), "the fixture split the index already");
    assert_eq!(r.stat(), Some((1, 1, 0, "+1 -1".into())));
    assert_eq!(shared(&r), Vec::<OsString>::new(), "the count wrote a shared index");
}

/// core.splitIndex in the repo's config, an index not yet split, and an
/// untracked file: the add on the index copy writes no shared index file into
/// the real .git (#2388).
#[test]
fn a_split_index_repo_with_an_untracked_file_gets_no_shared_index_file() {
    let r = Repo::new("split-new");
    r.commit("a.txt", "a\n", "first");
    r.git(&["config", "core.splitIndex", "true"]);
    r.write("a.txt", "b\n");
    r.write("n.txt", "n\n");
    assert_eq!(shared(&r), Vec::<OsString>::new(), "the fixture split the index already");
    assert_eq!(r.stat(), Some((1, 1, 1, "+1 -1  ?1 new".into())));
    assert_eq!(shared(&r), Vec::<OsString>::new(), "the count wrote a shared index");
}

/// A real index split before the scan, then a tracked change and an untracked
/// file: the count leaves the same shared index files in .git (#2388). One new
/// entry in a one-file index is past splitIndex.maxPercentChange, so an add that
/// kept the copy split would write a new one. Names only: git freshens the
/// shared index's mtime on every read of a split index.
#[test]
fn an_index_split_before_the_scan_gets_no_new_shared_index_file() {
    let r = Repo::new("split-old");
    r.commit("a.txt", "a\n", "first");
    r.git(&["config", "core.splitIndex", "true"]);
    r.git(&["update-index", "--split-index"]);
    let before = shared(&r);
    assert_eq!(before.len(), 1, "the fixture never split the index: {before:?}");
    r.write("a.txt", "b\n");
    r.write("n.txt", "n\n");
    assert_eq!(r.stat(), Some((1, 1, 1, "+1 -1  ?1 new".into())));
    assert_eq!(shared(&r), before, "the count wrote a shared index");
}

/// A cone checkout with a sparse index: in/a and out/b committed, out/ collapsed
/// to one sparse directory entry, then in/a edited and in/n and out/u untracked.
fn sparse_index(tag: &str) -> Repo {
    let r = Repo::new(tag);
    r.write("in/a", "a\n");
    r.write("out/b", "b\n");
    r.commit("top", "t\n", "first");
    r.git(&["sparse-checkout", "set", "--cone", "--sparse-index", "in"]);
    assert_eq!(
        r.git(&["ls-files", "--sparse"]),
        "in/a\nout/\ntop",
        "the fixture's index is not sparse"
    );
    r.write("in/a", "a2\n");
    r.write("in/n", "n\n");
    r.write("out/u", "u\n");
    r
}

/// An untracked file in a collapsed folder of a sparse-index repo: the add -N on
/// the index copy crashed in git 2.53 (exit 139), so the count gave none. The
/// copy is written full, and the count names the edit and both new files (#2412).
#[test]
fn a_sparse_index_repo_with_an_untracked_file_in_a_collapsed_folder_is_counted() {
    let r = sparse_index("sparse-index");
    assert_eq!(r.stat(), Some((1, 1, 2, "+1 -1  ?2 new".into())));
}

/// The count leaves a sparse index's real index byte for byte as it was, still
/// sparse: out/ is one entry once out/u is gone (#2412). A read with out/u on
/// disk lists out/b, from an expansion in memory only.
#[test]
fn the_count_leaves_a_sparse_index_sparse() {
    let r = sparse_index("sparse-keep");
    let before = std::fs::read(r.0.join(".git/index")).unwrap();
    assert_eq!(r.stat(), Some((1, 1, 2, "+1 -1  ?2 new".into())));
    assert_eq!(
        std::fs::read(r.0.join(".git/index")).unwrap(),
        before,
        "the count rewrote the real index"
    );
    std::fs::remove_dir_all(r.0.join("out")).unwrap();
    assert_eq!(r.git(&["ls-files", "--sparse"]), "in/a\nout/\ntop");
}

/// The count row above passes on a git with git's own fix (2.56 and later)
/// whatever command() passes. Here a git first on PATH logs each call's
/// GIT_INDEX_FILE and arguments: every git on the index copy passes
/// `-c index.sparse=false`, and no other git does (#2412).
#[test]
fn only_the_gits_on_the_index_copy_write_it_full() {
    let r = sparse_index("sparse-args");
    let bin = Repo::plain("sparse-args-bin");
    let tmp = Repo::plain("sparse-args-tmp");
    let path = std::env::var_os("PATH").unwrap_or_default();
    let real = std::env::split_paths(&path).map(|d| d.join("git")).find(|g| g.is_file());
    let real = real.expect("a git on PATH");
    let log = bin.0.join("log");
    let body = format!(
        "#!/bin/sh\nprintf '%s|%s\\n' \"${{GIT_INDEX_FILE-}}\" \"$*\" >> '{}'\nexec '{}' \"$@\"\n",
        log.display(),
        real.display()
    );
    // fake::write_exec: a script this process wrote itself and then runs can fail ETXTBSY
    // while a parallel test forks (#1764).
    fake::write_exec(&bin.0.join("git"), &body);
    let first = std::iter::once(bin.0.clone()).chain(std::env::split_paths(&path));
    let o = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["diffstat", &r.dir()])
        .env("PATH", std::env::join_paths(first).unwrap())
        .env("TMPDIR", &tmp.0)
        .output()
        .unwrap();
    let log = std::fs::read_to_string(&log).unwrap_or_default();
    let kinds: std::collections::BTreeSet<&str> = log
        .lines()
        .map(|l| {
            let (index, args) = l.split_once('|').unwrap_or(("", l));
            match (!index.is_empty(), format!(" {args} ").contains(" -c index.sparse=false ")) {
                (true, true) => "copy+flag",
                (true, false) => "copy",
                (false, true) => "real+flag",
                (false, false) => "real",
            }
        })
        .collect();
    assert_eq!((o.status.code(), kinds), (Some(0), ["copy+flag", "real"].into()), "{log}");
}

/// `cockpit-tui diffstat` on a one-commit repo with a change, under a git first
/// on PATH that exits `code` from rev-parse --verify and logs that call (#2277):
/// the exit, stdout, and the logged calls.
fn diffstat_under_verify(tag: &str, code: u8) -> (Option<i32>, String, Vec<String>) {
    let r = Repo::new(tag);
    r.commit("a.txt", "a\n", "first");
    r.write("a.txt", "a\nb\n");
    let bin = Repo::plain(&format!("{tag}-bin"));
    let tmp = Repo::plain(&format!("{tag}-tmp"));
    let path = std::env::var_os("PATH").unwrap_or_default();
    let real = std::env::split_paths(&path).map(|d| d.join("git")).find(|g| g.is_file());
    let real = real.expect("a git on PATH");
    let hit = bin.0.join("hit");
    let body = format!(
        "#!/bin/sh\nfor a; do [ \"$a\" = --verify ] && {{ printf '%s\\n' \"$*\" >> '{}'; exit {code}; }}; done\nexec '{}' \"$@\"\n",
        hit.display(),
        real.display()
    );
    let shim = bin.0.join("git");
    std::fs::write(&shim, body).unwrap();
    std::fs::set_permissions(&shim, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let first = std::iter::once(bin.0.clone()).chain(std::env::split_paths(&path));
    let o = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["diffstat", &r.dir()])
        .env("PATH", std::env::join_paths(first).unwrap())
        .env("TMPDIR", &tmp.0)
        .output()
        .unwrap();
    let log = std::fs::read_to_string(&hit).unwrap_or_default();
    let hits = log.lines().map(String::from).collect();
    (o.status.code(), String::from_utf8_lossy(&o.stdout).into_owned(), hits)
}

/// #2277: a HEAD git failed to read (exit 128) is no repo with no commit: no
/// count, as when the diff itself fails, never the diff against nothing.
#[test]
fn a_head_git_fails_to_read_gives_no_diff_count() {
    let (code, out, hits) = diffstat_under_verify("verify128", 128);
    assert_eq!((code, out), (Some(1), String::new()));
    assert!(hits.len() == 1 && hits[0].contains("rev-parse --verify -q HEAD"), "{hits:?}");
}

/// #2277, a green control: rev-parse --verify exiting 1 is a repo with no
/// commit yet, counted against nothing.
#[test]
fn a_head_read_that_exits_1_counts_as_no_commit_yet() {
    let (code, out, hits) = diffstat_under_verify("verify1", 1);
    assert_eq!((code, out.is_empty()), (Some(0), false), "{out}");
    assert!(hits.len() == 1 && hits[0].contains("rev-parse --verify -q HEAD"), "{hits:?}");
}

/// A sleep only the slow-git rows start (#2367). A pid the stand-in writes is
/// read as that sleep only while its command line holds this, so no row reads or
/// signals a pid the kernel gave to another process.
const NAP: &str = "61.2367";

/// A one-commit repo with a change, and a stand-in git first on PATH whose `status`
/// runs `line` in `bin`'s folder, where it writes pid files of sleeps of [`NAP`];
/// every other call is the real git's (#2367).
struct SlowGit {
    repo: Repo,
    bin: Repo,
    tmp: Repo,
    path: std::ffi::OsString,
}

impl SlowGit {
    fn new(tag: &str, line: &str) -> SlowGit {
        let repo = Repo::new(tag);
        repo.commit("a.txt", "a\n", "first");
        repo.write("a.txt", "b\n");
        let bin = Repo::plain(&format!("{tag}-bin"));
        let tmp = Repo::plain(&format!("{tag}-tmp"));
        let path = std::env::var_os("PATH").unwrap_or_default();
        let real = std::env::split_paths(&path).map(|d| d.join("git")).find(|g| g.is_file());
        let real = real.expect("a git on PATH");
        let body = format!(
            "#!/bin/sh\nfor a; do [ \"$a\" = status ] && {{ cd '{}' || exit 1; {line}; exit 1; }}; done\nexec '{}' \"$@\"\n",
            bin.0.display(),
            real.display()
        );
        let shim = bin.0.join("git");
        std::fs::write(&shim, body).unwrap();
        std::fs::set_permissions(&shim, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let first = std::iter::once(bin.0.clone()).chain(std::env::split_paths(&path));
        let path = std::env::join_paths(first).unwrap();
        SlowGit { repo, bin, tmp, path }
    }

    /// `cockpit-tui diffstat` on the repo, under the stand-in.
    fn diffstat(&self) -> std::process::Child {
        self.verb("diffstat")
    }

    /// `cockpit-tui <verb> <repo>` under the stand-in, its output piped.
    fn verb(&self, verb: &str) -> std::process::Child {
        Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
            .args([verb, &self.repo.dir()])
            .env("PATH", &self.path)
            .env("TMPDIR", &self.tmp.0)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    }

    /// The pid the stand-in wrote to `name`, waited for up to 10 s.
    fn pid(&self, name: &str) -> i32 {
        let t = std::time::Instant::now();
        loop {
            let read = std::fs::read_to_string(self.bin.0.join(name)).ok();
            if let Some(p) = read.and_then(|s| s.trim().parse().ok()) {
                return p;
            }
            assert!(t.elapsed() < Duration::from_secs(10), "the stand-in wrote no {name}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Whether the sleep `pid` is gone within 3 s: no process, a zombie (no command
    /// line), or one that is no sleep of [`NAP`].
    fn gone(pid: i32) -> bool {
        let t = std::time::Instant::now();
        while Self::nap(pid) {
            if t.elapsed() > Duration::from_secs(3) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        true
    }

    /// Waits up to 10 s for `pid` to be a live sleep of [`NAP`]: the stand-in writes its pid
    /// before its exec, and until then a pid that is still the shell reads as gone.
    fn became(pid: i32) {
        let t = std::time::Instant::now();
        while !Self::nap(pid) {
            assert!(t.elapsed() < Duration::from_secs(10), "the stand-in {pid} never became the sleep");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Whether `pid` is a live sleep of [`NAP`].
    fn nap(pid: i32) -> bool {
        let line = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        line.windows(NAP.len()).any(|w| w == NAP.as_bytes())
    }
}

/// Every sleep the stand-in wrote a pid for and that is still that sleep is
/// killed, so no row leaves one behind, red or green.
impl Drop for SlowGit {
    fn drop(&mut self) {
        for name in ["pid", "gpid"] {
            let read = std::fs::read_to_string(self.bin.0.join(name)).ok();
            if let Some(p) = read.and_then(|s| s.trim().parse::<i32>().ok())
                && Self::nap(p)
            {
                // SAFETY: kill takes two integers and touches no memory; p was just
                // checked to be this row's sleep
                unsafe { libc::kill(p, libc::SIGKILL) };
            }
        }
    }
}

/// `child`, started at `t`, waited for until `limit` past `t`, then killed: its exit
/// code, stdout, stderr and how long it ran since `t`. A code of None is a child that
/// outlived `limit`.
fn waited(mut child: std::process::Child, t: std::time::Instant, limit: Duration) -> (Option<i32>, String, String, Duration) {
    let code = loop {
        if let Some(st) = child.try_wait().unwrap() {
            break st.code();
        }
        if t.elapsed() > limit {
            child.kill().unwrap();
            child.wait().unwrap();
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let took = t.elapsed();
    let read = |r: Option<&mut dyn io::Read>| {
        let mut s = String::new();
        if let Some(r) = r {
            r.read_to_string(&mut s).unwrap();
        }
        s
    };
    let out = read(child.stdout.as_mut().map(|r| r as &mut dyn io::Read));
    let err = read(child.stderr.as_mut().map(|r| r as &mut dyn io::Read));
    (code, out, err, took)
}

/// #2367: a diff count whose git outlives the scan's 20 s is killed with its
/// process group, a sleep it forked included, and says so: exit 3 and one line on
/// stderr, never a count.
#[test]
fn a_diff_count_past_its_limit_is_killed_with_its_group_and_says_so() {
    let line = format!("sleep {NAP} & echo $! > gpid; echo $$ > pid; exec sleep {NAP}");
    let s = SlowGit::new("limit", &line);
    let t = std::time::Instant::now();
    let child = s.diffstat();
    let (pid, gpid) = (s.pid("pid"), s.pid("gpid"));
    SlowGit::became(pid);
    SlowGit::became(gpid);
    let (code, out, err, took) = waited(child, t, Duration::from_secs(45));
    assert_eq!(code, Some(3), "exit after {took:?}, stderr {err:?}");
    assert_eq!(
        (out.as_str(), err.as_str()),
        ("", "cockpit-tui: diffstat: git timed out after 20 s\n")
    );
    assert!(
        took >= Duration::from_secs(20) && took < Duration::from_secs(30),
        "it ended after {took:?}"
    );
    assert!(SlowGit::gone(pid), "the stand-in git {pid} outlived the kill");
    assert!(SlowGit::gone(gpid), "the sleep {gpid} it forked outlived the kill");
}

/// #2367: a diff count ended mid-scan takes its git with it: a SIGKILL to
/// `cockpit-tui diffstat` leaves no git of its own running. The stand-in waits 0.5 s
/// between writing its pid and its exec, so a kill before [`SlowGit::became`] would find
/// the shell, which reads as gone, and pass even where the git outlives the kill.
#[test]
fn a_diff_count_killed_mid_scan_leaves_no_git_behind() {
    let line = format!("echo $$ > pid; sleep 0.5; exec sleep {NAP}");
    let s = SlowGit::new("orphan", &line);
    let mut child = s.diffstat();
    let pid = s.pid("pid");
    SlowGit::became(pid);
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(SlowGit::gone(pid), "the stand-in git {pid} outlived cockpit-tui diffstat");
}

/// #2585: `cockpit-tui nested-repos` names each untracked nested repo, with a commit or none,
/// as an exclude from the root, NUL-ended, and nothing else: not a plain untracked file, not a
/// tracked one.
#[test]
fn nested_repos_names_each_untracked_nested_repo_as_an_exclude() {
    let r = Repo::new("nested-verb");
    r.commit("a.txt", "a\n", "first");
    r.sh("git init -q inner; cd inner; echo z > z; git add z; git -c user.name=t -c user.email=t@t commit -qm z");
    r.sh("mkdir -p sub; git init -q sub/empty; echo y > sub/empty/y; echo n > plain.txt; echo b >> a.txt");
    let o = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["nested-repos", &r.dir()])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(
        (o.status.code(), o.stdout.as_slice(), String::from_utf8_lossy(&o.stderr).as_ref()),
        (
            Some(0),
            b":(top,exclude,literal)inner\0:(top,exclude,literal)sub/empty\0".as_slice(),
            ""
        )
    );
}

/// #2585: `nested-repos` whose status outlives the scan's 20 s is killed with its group and
/// says so: exit 3, one line on stderr, nothing on stdout.
#[test]
fn nested_repos_past_its_limit_is_killed_and_says_so() {
    let s = SlowGit::new("nested-limit", &format!("echo $$ > pid; exec sleep {NAP}"));
    let t = std::time::Instant::now();
    let child = s.verb("nested-repos");
    let pid = s.pid("pid");
    SlowGit::became(pid);
    let (code, out, err, took) = waited(child, t, Duration::from_secs(45));
    assert_eq!(code, Some(3), "exit after {took:?}, stderr {err:?}");
    assert_eq!(
        (out.as_str(), err.as_str()),
        ("", "cockpit-tui: nested-repos: git timed out after 20 s\n")
    );
    assert!(
        took >= Duration::from_secs(20) && took < Duration::from_secs(30),
        "it ended after {took:?}"
    );
    assert!(SlowGit::gone(pid), "the stand-in git {pid} outlived the kill");
}
