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

fn diffstat_in(r: &Repo, cwd: &Path, tmpdir: &Path) -> String {
    let o = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["diffstat", &r.dir()])
        .current_dir(cwd)
        .env("TMPDIR", tmpdir)
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout).into_owned()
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
    fake::write_exec(&bin.0.join("git"), &body);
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
        fake::write_exec(&bin.0.join("git"), &body);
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
