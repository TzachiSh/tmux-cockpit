//! What the branch popup reads from git (#246). Every call goes through
//! `gitsafe`'s flags, so a repo's own config runs nothing as the user, and under a time limit:
//! a git past it is killed with its group, and `Err` carries gitsafe's words for it (#2367).
//! A git that fails is said, never read as empty output: each reader takes as an answer only the
//! exits its command gives one (#2582).
use super::gitsafe::{BRANCH, OnBranch, PROBE_WAIT, SCAN_WAIT, Said, branch_said, git_said_within, no_repo, said_why};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Branch {
    /// The ref without its namespace: `main`, or `origin/main` for a remote-only one.
    pub name: String,
    pub remote: bool,
    pub age: String,
    pub current: bool,
    /// The full path of the other worktree that has it checked out.
    pub elsewhere: Option<String>,
}

impl Branch {
    /// The full ref, so a name that looks like an option or a path is neither.
    pub fn full_ref(&self) -> String {
        format!("refs/{}/{}", if self.remote { "remotes" } else { "heads" }, self.name)
    }
}

/// Each git here: [`git_said_within`] in `dir` within [`PROBE_WAIT`].
fn said(dir: &str, args: &[&str]) -> Said {
    git_said_within(dir, args, PROBE_WAIT)
}

/// [`said`]'s stdout when git exits 0; any other end in [`said_why`]'s words.
fn read(dir: &str, args: &[&str]) -> Result<String, String> {
    said(dir, args).map_err(|(code, err)| said_why(code, &err))
}

/// False when `dir` is not inside a git repository: git says so ([`no_repo`]). Any other
/// failure, a repo git refuses (safe.directory) or a git that cannot start, is said.
pub fn is_repo(dir: &str) -> Result<bool, String> {
    match said(dir, &["rev-parse", "--git-dir"]) {
        Ok(out) => Ok(!out.trim().is_empty()),
        Err((code, err)) if no_repo(code, &err) => Ok(false),
        Err((code, err)) => Err(said_why(code, &err)),
    }
}

fn refs(dir: &str, ns: &str) -> Result<Vec<(String, String)>, String> {
    let out = read(
        dir,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname)%09%(committerdate:relative)",
            ns,
        ],
    )?;
    Ok(out
        .lines()
        .filter_map(|l| {
            let (r, age) = l.split_once('\t')?;
            Some((r.strip_prefix(ns)?.strip_prefix('/')?.to_string(), age.to_string()))
        })
        .collect())
}

/// Every worktree as `(path, branch)`. `-z` keeps a path with a newline in one
/// record, but needs git 2.36; older git rejects it and prints nothing, so the
/// plain porcelain is read instead, and a record whose path was cut by a newline
/// (a line that is no worktree attribute) is dropped rather than guessed at. So
/// is one that is not this repo's (#348, #532): a newline name can forge a whole
/// `worktree <dir>` line, and `<dir>` may be any checkout. See [`ours`].
/// git's main record is no tree when it is the common git dir (`--separate-git-dir`, a
/// submodule's, a bare repo's) or carries `bare` (a bare repo in `<proj>/.git`, listed
/// as `<proj>`, or `core.bare` on a normal repo). Either is dropped, whatever sits in it
/// (#537, #560): [`records`] drops a bare record, `-z` a common dir, and the fallback's
/// [`ours`] any git dir. A main checkout or a linked tree is neither, wherever listed.
fn worktrees(dir: &str, top: &str) -> Result<Vec<(String, Option<String>)>, String> {
    // Asked from the top: before 2.13 the answer was the cwd's prefix plus a path from the top.
    let top = if top.is_empty() { dir } else { top };
    let common = read(top, &["rev-parse", "--git-common-dir"])?;
    let common = common.trim_end_matches('\n');
    if common.is_empty() {
        return Ok(Vec::new());
    }
    let common = Path::new(top).join(common);
    // git before 2.36 has no -z and exits non-zero: the plain listing below, as before (#2582
    // keeps this path as it was). A git that did not exit by itself is said.
    let z = match said(dir, &["worktree", "list", "--porcelain", "-z"]) {
        Ok(z) => z,
        Err((Some(_), _)) => String::new(),
        Err((None, why)) => return Err(why),
    };
    if !z.is_empty() {
        let mut v = records(z.split('\0'), true);
        v.retain(|(p, _)| !same(Path::new(p), &common));
        return Ok(v);
    }
    let plain = read(dir, &["worktree", "list", "--porcelain"])?;
    let mut v = records(plain.split('\n'), false);
    v.retain(|(p, b)| ours(Path::new(p), b.as_deref(), &common));
    Ok(v)
}

/// True for a worktree of the repo whose common dir is `common`, and holding `branch`
/// if it names one. A forged record can pair a real tree's path with a cut tree's branch
/// line; that tree's own HEAD names its real branch. A path that is gone is kept only as
/// git would call it prunable.
fn ours(p: &Path, branch: Option<&str>, common: &Path) -> bool {
    if !p.exists() {
        return prunable(p, common);
    }
    let Some(e) = entry(p, common) else { return false };
    branch.is_none_or(|b| heads(&e.join("HEAD"), b))
}

/// True when the HEAD file `head` names `refs/heads/<b>`, as [`head_line`] reads it.
fn heads(head: &Path, b: &str) -> bool {
    head_line(head).is_some_and(|h| h.strip_prefix("ref: refs/heads/") == Some(b))
}

/// What a HEAD file says, the one reading of it (#2467). A symlink into `refs/`, which
/// `core.preferSymlinkRefs` writes, is `ref: <target>`, whether that ref is loose, packed
/// or not yet born, as git's files backend reads it. Else the file's first line, through
/// any other link. None when neither reads.
pub(crate) fn head_line(head: &Path) -> Option<String> {
    if let Ok(t) = std::fs::read_link(head) {
        let t = t.to_string_lossy();
        if t.starts_with("refs/") {
            return Some(format!("ref: {t}"));
        }
    }
    first_line(head)
}

/// True when some `<common>/worktrees/*/gitdir` names `<p>/.git`, as git decides that
/// a gone tree is prunable. The file is read whole, as git reads it, and a relative one
/// is taken from its entry. A text compare, since a missing path has no inode, after
/// [`lexical`] on both sides: `--relative-paths` writes `../../../../<tree>/.git` (#555),
/// and git lists an absolute `gitdir` as written, `x/..` and all (#584). As text, not
/// through the filesystem: git resolves a relative `gitdir` with realpath, so a symlink
/// before a `..` (only a hand-edited file holds one) makes git list a path this compare
/// does not find, and the gone tree is dropped.
fn prunable(p: &Path, common: &Path) -> bool {
    use std::io::Read;
    let want = lexical(&p.join(".git"));
    let Ok(dir) = std::fs::read_dir(common.join("worktrees")) else {
        return false;
    };
    dir.flatten().any(|d| {
        let mut s = String::new();
        let f = std::fs::File::open(d.path().join("gitdir"));
        let read = f.and_then(|f| f.take(4096).read_to_string(&mut s)).is_ok();
        let b = s.trim_end_matches(['\n', '\r']);
        read && !b.is_empty() && lexical(&d.path().join(b)) == want
    })
}

/// `p` with `.` dropped and each `..` taking off the part before it, as text, so a path
/// that is gone resolves too: no canonicalize. `/..` is `/`, as for git. A symlink is a
/// name like any other: `link/..` drops it. `p` must be absolute: a relative one stays
/// relative.
fn lexical(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

/// The git dir of the tree at `p` when the tree is this repo's. The main checkout's
/// `.git` is the common dir; a linked tree's `.git` file names a dir in its
/// `worktrees/` whose `gitdir` file names that `.git` back. Links are followed, as
/// git follows them.
fn entry(p: &Path, common: &Path) -> Option<PathBuf> {
    let dot = p.join(".git");
    if dot.is_dir() {
        return same(&dot, common).then_some(dot);
    }
    let g = p.join(first_line(&dot)?.strip_prefix("gitdir: ")?);
    let home = same(&g.join(".."), &common.join("worktrees"));
    let back = home && first_line(&g.join("gitdir")).is_some_and(|b| same(&g.join(b), &dot));
    back.then_some(g)
}

/// Both paths exist and are the same file (device and inode), as the shell's `-ef`.
fn same(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let id = |p: &Path| std::fs::metadata(p).map(|m| (m.dev(), m.ino()));
    matches!((id(a), id(b)), (Ok(x), Ok(y)) if x == y)
}

/// The first line of a regular file, read no further than 4 KiB, its CR cut and any byte
/// that is not UTF-8 read as U+FFFD, as a branch name may hold one.
fn first_line(f: &Path) -> Option<String> {
    use std::io::Read;
    if !f.is_file() {
        return None;
    }
    let mut b = Vec::new();
    std::fs::File::open(f).ok()?.take(4096).read_to_end(&mut b).ok()?;
    let s = String::from_utf8_lossy(&b);
    let l = s.split('\n').next()?.trim_end_matches('\r');
    (!l.is_empty()).then(|| l.to_string())
}

fn records<'a>(fields: impl Iterator<Item = &'a str>, nul: bool) -> Vec<(String, Option<String>)> {
    // As git's porcelain prints them: each label is a whole line, and `locked`
    // and `prunable` may also carry a reason after a space.
    const LABELS: [&str; 4] = ["bare", "detached", "locked", "prunable"];
    const PREFIXES: [&str; 4] = ["HEAD ", "branch ", "locked ", "prunable "];
    let attr = |f: &str| LABELS.contains(&f) || PREFIXES.iter().any(|a| f.starts_with(a));
    let mut out = Vec::new();
    // (path, branch, not cut, carries bare)
    let mut cur: Option<(String, Option<String>, bool, bool)> = None;
    let mut flush = |cur: &mut Option<(String, Option<String>, bool, bool)>| {
        // An empty path names nothing, and a bare record is a git dir; tmux-branch drops both.
        if let Some((p, b, true, false)) = cur.take()
            && !p.is_empty()
        {
            out.push((p, b));
        }
    };
    for f in fields {
        if let Some(p) = f.strip_prefix("worktree ") {
            flush(&mut cur);
            cur = Some((p.to_string(), None, true, false));
        } else if let Some((_, b, ok, bare)) = cur.as_mut() {
            if let Some(r) = f.strip_prefix("branch refs/heads/") {
                *b = Some(r.to_string());
            } else if f == "bare" {
                *bare = true;
            } else if !nul && !f.is_empty() && !attr(f) {
                *ok = false;
            }
        }
    }
    flush(&mut cur);
    out
}

/// Branch name to the other worktree's full path, for every linked
/// worktree that is not `dir`'s own: git refuses to switch to those.
fn elsewhere(dir: &str) -> Result<Vec<(String, String)>, String> {
    let top = read(dir, &["rev-parse", "--show-toplevel"])?;
    let top = top.trim_end_matches('\n');
    Ok(worktrees(dir, top)?
        .into_iter()
        .filter_map(|(p, b)| if p == top { None } else { Some((b?, p)) })
        .collect())
}

/// Every worktree path of `dir`'s repo, the main checkout included, as [`worktrees`]
/// lists them: what goto may go to (#303).
pub fn worktree_paths(dir: &str) -> Result<Vec<String>, String> {
    let top = read(dir, &["rev-parse", "--show-toplevel"])?;
    Ok(worktrees(dir, top.trim_end_matches('\n'))?.into_iter().map(|(p, _)| p).collect())
}

/// The branch checked out in `dir`'s tree, or "" on a detached HEAD, as [`branch_said`] reads it.
pub fn current(dir: &str) -> Result<String, String> {
    match branch_said(said(dir, &BRANCH))? {
        OnBranch::Named(b) => Ok(b),
        OnBranch::Detached => Ok(String::new()),
        OnBranch::NoRepo => Err(format!("{dir} is in no git repository")),
    }
}

/// True when the full ref `r` (`refs/heads/x`, `refs/remotes/o/x`) exists. A
/// for-each-ref pattern also matches the refs below it, so the line must be `r` itself.
pub fn has_ref(dir: &str, r: &str) -> Result<bool, String> {
    Ok(read(dir, &["for-each-ref", "--format=%(refname)", r])?.lines().any(|l| l == r))
}

/// Local branches by most recent commit, then remote-only ones the same way.
pub fn list(dir: &str) -> Result<Vec<Branch>, String> {
    let cur = current(dir)?;
    let cur = cur.as_str();
    let wt = elsewhere(dir)?;
    let local = refs(dir, "refs/heads")?;
    let mut out: Vec<Branch> = local
        .iter()
        .map(|(n, age)| Branch {
            name: n.clone(),
            remote: false,
            age: age.clone(),
            current: n == cur,
            elsewhere: wt.iter().find(|(b, _)| b == n).map(|(_, d)| d.clone()),
        })
        .collect();
    for (r, age) in refs(dir, "refs/remotes")? {
        // origin/HEAD is a pointer, not a branch; and a local branch of that name wins
        let Some((_, short)) = r.split_once('/') else { continue };
        if short == "HEAD" || local.iter().any(|(n, _)| n == short) {
            continue;
        }
        out.push(Branch {
            name: r,
            remote: true,
            age,
            current: false,
            elsewhere: None,
        });
    }
    Ok(out)
}

/// `git log --graph` of one branch, as plain text, within [`SCAN_WAIT`]: a walk of history,
/// not a quick read.
pub fn graph(dir: &str, b: &Branch) -> Result<String, String> {
    let r = b.full_ref();
    let args = ["log", "--graph", "--oneline", "--decorate", "--no-color", "-30", r.as_str(), "--"];
    git_said_within(dir, &args, SCAN_WAIT).map_err(|(code, err)| said_why(code, &err))
}

/// Git's own rule for a new branch name. `--branch` prints the name when it is
/// valid and nothing when it is not; it also expands `@{-1}`, so an echo that
/// differs from the input is refused too. A bad name makes git die with
/// `die("'%s' is not a valid branch name", arg)` (builtin/check-ref-format.c, the same in git
/// v2.25.0 and v2.53.0), untranslated, so exit 128 with that line is an invalid name. Any other
/// failure is said in [`said_why`]'s words (#2582).
pub fn valid_name(dir: &str, name: &str) -> Result<bool, String> {
    if name.is_empty() {
        return Ok(false);
    }
    match said(dir, &["check-ref-format", "--branch", name]) {
        Ok(out) => Ok(out.trim_end_matches('\n') == name),
        Err((Some(128), err)) if bad_name(&err, name) => Ok(false),
        Err((code, err)) => Err(said_why(code, &err)),
    }
}

/// Whether git's stderr holds its die line for `name` as a bad branch name, at the start of a
/// line. Matched as a whole, since a bad name may itself hold a newline.
fn bad_name(err: &str, name: &str) -> bool {
    format!("\n{err}").contains(&format!("\nfatal: '{name}' is not a valid branch name\n"))
}

#[cfg(test)]
mod tests {
    use super::{records, same, worktrees};
    use std::path::Path;
    use std::process::Command;

    fn plain(s: &str) -> Vec<(String, Option<String>)> {
        records(s.split('\n'), false)
    }

    #[test]
    fn a_whole_detached_line_is_a_label_that_keeps_the_record() {
        let got = plain("worktree /none/d\nHEAD 0\ndetached\n");
        assert_eq!(got, [("/none/d".to_string(), None)]);
    }

    #[test]
    fn a_record_carrying_bare_is_a_git_dir_and_dropped_with_z_and_without() {
        let z = "worktree /p\0bare\0\0worktree /p/wa\0HEAD 0\0branch refs/heads/wa\0\0";
        let want = [("/p/wa".to_string(), Some("wa".to_string()))];
        assert_eq!(records(z.split('\0'), true), want, "-z");
        assert_eq!(plain(&z.replace('\0', "\n")), want, "plain");
    }

    fn git(dir: &Path, args: &[&str]) {
        let mut c = Command::new("git");
        c.arg("-C").arg(dir).args(args);
        let c = c.env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@e");
        let c = c.env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@e");
        assert!(c.status().unwrap().success(), "git {args:?}");
    }

    #[test]
    fn a_bare_main_record_that_is_not_the_common_dir_is_dropped() {
        let d = std::env::temp_dir().join(format!("cockpit-bare560-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let d = std::fs::canonicalize(&d).unwrap();
        let s = |p: &str| d.join(p).to_str().unwrap().to_string();
        git(&d, &["init", "-q", "-b", "main", "src"]);
        git(&d.join("src"), &["commit", "-q", "--allow-empty", "-m", "i"]);
        git(&d, &["clone", "-q", "--bare", &s("src"), &s("proj/.git")]);
        git(&d.join("proj"), &["worktree", "add", "-q", "-b", "pw", &s("proj/wa")]);
        git(&d.join("src"), &["worktree", "add", "-q", "-b", "nw", &s("nb-wc")]);
        git(&d.join("src"), &["config", "core.bare", "true"]);
        let got = [s("proj/wa"), s("nb-wc")].map(|w| worktrees(&w, &w).unwrap());
        let _ = std::fs::remove_dir_all(&d);
        let want = [s("proj/wa"), s("nb-wc")].map(|w| vec![w.clone()]);
        assert_eq!(got.map(|v| v.into_iter().map(|(p, _)| p).collect::<Vec<_>>()), want);
    }

    #[test]
    fn locked_and_prunable_are_labels_alone_or_before_a_space_and_a_reason() {
        for l in ["locked", "locked on usb", "prunable", "prunable gitdir gone"] {
            let got = plain(&format!("worktree /none/d\nHEAD 0\n{l}\n"));
            assert_eq!(got, [("/none/d".to_string(), None)], "{l}");
        }
    }

    #[test]
    fn a_line_that_only_starts_with_locked_or_prunable_cuts_the_record() {
        for l in ["lockedx", "prunablex", "locked\tx"] {
            let got = plain(&format!("worktree /none/d\n{l}\nHEAD 0\nbranch refs/heads/c\n"));
            assert_eq!(got, [], "{l}");
        }
    }

    #[test]
    fn same_is_one_inode_so_a_hard_link_is_the_same_file_as_the_shells_ef() {
        let d = std::env::temp_dir().join(format!("cockpit-same-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a"), "x").unwrap();
        std::fs::hard_link(d.join("a"), d.join("b")).unwrap();
        std::fs::write(d.join("c"), "x").unwrap();
        let (ab, ac) = (same(&d.join("a"), &d.join("b")), same(&d.join("a"), &d.join("c")));
        let _ = std::fs::remove_dir_all(&d);
        assert!(ab, "a hard link");
        assert!(!ac, "a copy");
    }

    #[test]
    fn an_empty_worktree_path_is_dropped() {
        let got = plain("worktree /none/x\nworktree \nHEAD 0\nbranch refs/heads/e\n");
        assert_eq!(got, [("/none/x".to_string(), None)]);
    }
}
