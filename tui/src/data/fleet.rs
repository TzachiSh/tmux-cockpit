//! The board's per-agent git facts (#253): which repo each pane works in, its
//! branch and its diff stat. Runs on a thread the fetch starts, never on the
//! render path. [`scan`] makes one diff scan per distinct repo root among the
//! paths it is given, at most `PARALLEL` git processes in flight (the old
//! `COCKPIT_FLEET_PARALLEL=8`). The board runs [`locate_then_count`] instead,
//! one diff scan per folder, so a slow repo holds up no other (#2363), and its
//! repo and branch land before its counts.
use super::branches::head_line;
use super::gitsafe::{
    BRANCH, Changes, Head, NoStat, NotRun, OnBranch, PROBE_WAIT, Stat, branch_said, changes_since, head, in_no_repo, is_sha, last_commits,
    run_by, tree_stat,
};
use super::info::{BaseRead, own_commits, review_base};
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const PARALLEL: usize = 8;

/// `loc_of`'s `repo⑂branch[ · wt name]`, the `±` string and the repo root;
/// all empty outside a repo. A folder whose git dirs do not resolve (#2094), whose
/// rev-parse answer [`parse`] refuses (#2328), or whose HEAD [`head_at`] cannot read
/// (#2467), or in a repo git refuses or cannot read (#2662), has an empty loc and root, and
/// [`UNRESOLVED`] for its `±` string.
pub type Facts = (String, String, String);

/// The `±` string, and the stat the row shows, of a folder in a repo whose git
/// dir or common dir, as rev-parse printed them, does not resolve (#2094): one
/// removed after rev-parse answered, say. Or whose rev-parse answer has a shape
/// [`parse`] refuses, as a newline in a printed path gives (#2328). Or whose HEAD
/// [`head_at`] cannot read (#2467). Or where rev-parse failed and a `.git` is on the way up
/// ([`in_no_repo`], #2662). Which repo the folder is in, and whether it is a linked worktree,
/// then are not known, so the row names no repo and no branch, and
/// no diff scan runs for it.
pub const UNRESOLVED: &str = "unresolved";

/// The `±` string, and the stat the row shows, of a folder with no counts yet
/// whose scan has run for `GIT_WAIT` in data.rs or longer (#2363). Its loc and
/// root are what rev-parse found once that quick step answered
/// ([`Landing::Loc`]), so the row names its repo
/// and branch; they are empty while rev-parse has not answered either. The
/// counts land at a later read.
pub const GIT_SLOW: &str = "git slow";

/// The `±` string of a folder with no counts yet whose scan is under `GIT_WAIT`
/// old, as on the board's first read, which waits for no scan. Its stat is
/// blank: it turns [`GIT_SLOW`] once the scan is that old, or its counts land.
pub const GIT_PENDING: &str = "git pending";

/// The `±` string, and the stat the row shows, of a folder whose git ran past its limit and
/// was killed (#2367): its rev-parse past [`PROBE_WAIT`], with no loc, or its diff scan past
/// `SCAN_WAIT` (gitsafe), with the loc rev-parse found. It replaces the counts the folder had,
/// and the next scan comes at the folder's next refetch.
pub const GIT_TIMED_OUT: &str = "git timed out";

/// The `±` string, and the stat the row shows, of a folder whose git could not be waited for
/// (#2459): its rev-parse, with no loc, or its diff scan, with the loc rev-parse found.
pub const GIT_UNWAITED: &str = "git wait failed";

/// Where rev-parse ([`probe`]) places a folder.
pub enum Located {
    /// a relative path, or one [`in_no_repo`]
    NoRepo,
    /// in a repo whose git dir or common dir does not resolve, whose rev-parse
    /// answer [`parse`] refuses, or whose HEAD [`head_at`] cannot read, or a failed rev-parse
    /// under a `.git` ([`UNRESOLVED`])
    Unresolved,
    /// its rev-parse ran past [`PROBE_WAIT`] ([`GIT_TIMED_OUT`])
    TimedOut,
    /// the wait for its rev-parse failed ([`GIT_UNWAITED`], #2459)
    WaitFailed,
    /// in a repo: its root, its git dir as rev-parse printed it, and the row's
    /// `loc` ([`loc_of`])
    Repo { root: String, gitdir: String, loc: String },
}

impl Located {
    /// The folder's facts, with `pm` for a repo's `±` string. The one place
    /// a placed folder becomes [`Facts`].
    pub fn facts(&self, pm: &str) -> Facts {
        match self {
            Located::Repo { root, loc, .. } => (loc.clone(), pm.into(), root.clone()),
            Located::Unresolved => (String::new(), UNRESOLVED.into(), String::new()),
            Located::TimedOut => (String::new(), GIT_TIMED_OUT.into(), String::new()),
            Located::WaitFailed => (String::new(), GIT_UNWAITED.into(), String::new()),
            Located::NoRepo => Facts::default(),
        }
    }

    /// The root and git dir a diff scan ([`stat_of`]) needs: a repo's, none
    /// for any other folder, as no diff scan runs for it.
    pub fn repo(&self) -> Option<(&str, &str)> {
        match self {
            Located::Repo { root, gitdir, .. } => Some((root.as_str(), gitdir.as_str())),
            _ => None,
        }
    }
}

/// What [`locate_then_count`] hands on for a folder: its facts with no `±`
/// string once rev-parse has placed it in a repo, then its whole facts with
/// the time its own git took.
pub enum Landing {
    Loc(Facts),
    Done(Facts, Option<Arc<Work>>, Duration),
}

/// What [`locate_then_count`]'s `count` gives for a repo: the row's `±` string, and its [`Work`] where that was asked for.
pub type Counted = (String, Option<Arc<Work>>);

/// What the board shows of the work in a tree: its changes since the commit `prefix r` reviews from, none when git gave no
/// answer, its last commits, newest first, and the folder it is a worktree of, or its own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Work {
    pub changes: Option<Changes>,
    pub commits: Vec<(u64, String)>,
    pub main: String,
}

/// How many commits [`Work`] holds: the info screen's.
const COMMITS: usize = 2;

/// The [`Work`] in the tree at `root`.
pub fn work_of(root: &str, gitdir: &str) -> Work {
    let branch = branch_at(root).unwrap_or_default();
    let changes = match review_base(root, "auto", &branch, "") {
        BaseRead::Base(b) => changes_since(root, gitdir, &b.rev).ok(),
        _ => None,
    };
    let commits = own_commits(root, &branch).and_then(|range| last_commits(root, &range, COMMITS).ok());
    let main = project_at(root).unwrap_or_default();
    Work {
        changes,
        commits: commits.unwrap_or_default(),
        // a bare repo has no folder but its own
        main: main.strip_suffix("/.git").unwrap_or(&main).into(),
    }
}

/// The diff stat of the repo at `root`: the row's `±` string ([`pm_of`]).
pub fn stat_of(root: &str, gitdir: &str) -> String {
    pm_of(tree_stat(root, gitdir))
}

/// A diff count's `±` string: empty when git failed, [`GIT_TIMED_OUT`] when it ran past its
/// limit (#2367), [`GIT_UNWAITED`] when the wait for it failed (#2459).
fn pm_of(got: Result<Stat, NoStat>) -> String {
    match got {
        Ok(s) => s.3,
        Err(NoStat::Failed) => String::new(),
        Err(NoStat::TimedOut) => GIT_TIMED_OUT.into(),
        Err(NoStat::WaitFailed(_)) => GIT_UNWAITED.into(),
    }
}

/// What one scan found, and how many diff scans it took to find it.
pub struct Scan {
    pub facts: HashMap<String, Facts>,
    pub stats: usize,
}

/// How many threads `n` items get: never more than `PARALLEL`, never idle ones.
fn workers(n: usize) -> usize {
    n.min(PARALLEL)
}

/// `f` over `items` on up to `PARALLEL` threads, results in item order.
fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<Option<R>>> = Mutex::new(items.iter().map(|_| None).collect());
    std::thread::scope(|s| {
        for _ in 0..workers(items.len()) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(it) = items.get(i) else { break };
                    let r = f(it);
                    out.lock().unwrap()[i] = Some(r);
                }
            });
        }
    });
    out.into_inner().unwrap().into_iter().flatten().collect()
}

/// Facts for every distinct path in `paths`.
pub fn scan(paths: &[String]) -> Scan {
    let mut uniq: Vec<&String> = paths.iter().collect();
    uniq.sort();
    uniq.dedup();
    let probes = par_map(&uniq, |p| probe(p));
    let mut roots: Vec<(&str, &str)> = probes.iter().filter_map(Located::repo).collect();
    roots.sort();
    roots.dedup_by_key(|r| r.0);
    let stats = par_map(&roots, |(r, g)| stat_of(r, g));
    let by_root: HashMap<&str, &String> = roots.iter().map(|r| r.0).zip(&stats).collect();
    let facts = uniq
        .into_iter()
        .zip(&probes)
        .map(|(p, at)| {
            let pm = at.repo().map_or("", |(root, _)| by_root[root].as_str());
            (p.clone(), at.facts(pm))
        })
        .collect();
    Scan { facts, stats: roots.len() }
}

/// A folder [`locate_then_count`] placed in a repo, waiting for its count: the
/// folder, where it is, its root and git dir, and how long its rev-parse took.
type Placed<'a> = (&'a str, Located, (String, String), Duration);

/// The facts of each of `dirs`, handed to `land` as they come, on up to
/// `PARALLEL` threads. `locate` (rev-parse, [`probe`]) runs for every folder
/// before `count` (the diff scan, [`stat_of`]) runs for any, so a slow count
/// holds up no other folder's repo and branch, and a rev-parse that hangs holds
/// up only its own folder. A folder in a repo lands twice, [`Landing::Loc`]
/// and then [`Landing::Done`]; any other once, `Done`. The time `Done` carries
/// is that folder's rev-parse plus its count, not the waits between them.
pub fn locate_then_count<L, C, F>(dirs: &[String], locate: L, count: C, land: F)
where
    L: Fn(&str) -> Located + Sync,
    C: Fn(&str, &str) -> Counted + Sync,
    F: Fn(&str, Landing) + Sync,
{
    let next = AtomicUsize::new(0);
    // folders placed in a repo, waiting for their count, in the order placed
    let counts: Mutex<VecDeque<Placed>> = Mutex::new(VecDeque::new());
    std::thread::scope(|s| {
        for _ in 0..workers(dirs.len()) {
            s.spawn(|| {
                loop {
                    // every rev-parse is taken before any count
                    if let Some(d) = dirs.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let d = d.as_str();
                        let t = Instant::now();
                        let at = locate(d);
                        let took = t.elapsed();
                        match at.repo().map(|(root, gitdir)| (root.to_owned(), gitdir.to_owned())) {
                            None => land(d, Landing::Done(at.facts(""), None, took)),
                            Some(repo) => {
                                land(d, Landing::Loc(at.facts("")));
                                counts.lock().unwrap().push_back((d, at, repo, took));
                            }
                        }
                        continue;
                    }
                    let Some((d, at, (root, gitdir), took)) = counts.lock().unwrap().pop_front() else {
                        break;
                    };
                    let t = Instant::now();
                    let (pm, work) = count(&root, &gitdir);
                    land(d, Landing::Done(at.facts(&pm), work, took + t.elapsed()));
                }
            });
        }
    });
}

/// Where one absolute path is, from one rev-parse fork: its root, the git dir
/// as rev-parse printed it, and the row's `loc` ([`loc_of`]), its branch and worktree
/// from [`head_at`] on the git dir rev-parse found (#2467).
/// [`Located::Unresolved`] when the git dir or the common dir does not resolve
/// ([`real`]), as the repo and the worktree are not known then (#2094), when
/// rev-parse answered but [`parse`] refused the answer's shape: the fields are
/// not known then either (#2328), when [`head_at`] cannot read HEAD, and in a
/// repo git refuses or cannot read (#2662). [`Located::NoRepo`] for a relative
/// path, or in no repo ([`in_no_repo`]). [`Located::TimedOut`] when rev-parse and [`head_at`]'s git run
/// past [`PROBE_WAIT`] (#2367), [`Located::WaitFailed`] when the wait for either
/// failed (#2459).
pub(crate) fn probe(p: &str) -> Located {
    match located(p, Instant::now() + PROBE_WAIT) {
        Ok(at) => at,
        Err(NotRun::Late) => Located::TimedOut,
        Err(NotRun::WaitFailed(_)) => Located::WaitFailed,
    }
}

/// [`probe`]'s reading, its gits within `end`, and why one gave no answer.
fn located(p: &str, end: Instant) -> Result<Located, NotRun> {
    // #452: a relative path, or none, would describe the board's own tree
    if !Path::new(p).is_absolute() {
        return Ok(Located::NoRepo);
    }
    let args = ["rev-parse", "--show-toplevel", "--absolute-git-dir", "--git-common-dir"];
    let (code, out) = run_by(p, &[], None, &args, end)?;
    let out = String::from_utf8_lossy(&out);
    let Some([root, gd, common]) = parse(&out) else {
        return Ok(if in_no_repo(p, code) {
            Located::NoRepo
        } else {
            Located::Unresolved
        });
    };
    let Some((git_dir, common)) = real(p, &gd).zip(real(p, &common)) else {
        return Ok(Located::Unresolved);
    };
    Ok(match head_at(&git_dir, end)? {
        Some(at) => Located::Repo {
            loc: loc_of(&root, &common, &at),
            root,
            gitdir: gd,
        },
        None => Located::Unresolved,
    })
}

/// What a linked worktree's `loc` carries after the branch.
const WT: &str = " · wt ";

/// The rev-parse lines as `[root, git dir, common dir]`: exactly three (#2328), as a
/// newline inside a printed path adds a line and shifts every field after it, and no
/// rev-parse flag quotes the paths. Any other answer is None, two lines too (git <
/// 2.25 can skip the toplevel).
fn parse(out: &str) -> Option<[String; 3]> {
    let l: Vec<&str> = out.lines().collect();
    let [root, gd, common] = l[..] else { return None };
    Some([root, gd, common].map(String::from))
}

/// `d` as an absolute path with no symlinks, read relative to `dir`: rev-parse
/// prints the common dir relative to the directory it ran in (`../.git` from a
/// subdirectory). None when it does not resolve.
fn real(dir: &str, d: &str) -> Option<String> {
    std::fs::canonicalize(Path::new(dir).join(d)).ok().map(|r| r.display().to_string())
}

fn base(p: &str) -> &str {
    p.trim_end_matches('/').rsplit('/').next().unwrap_or(p)
}

/// What a git dir's HEAD names (#2467): a branch, born or not, or a detached HEAD's sha cut
/// to 7 characters.
#[derive(Debug, PartialEq, Eq)]
pub enum At {
    Branch(String),
    Detached(String),
}

/// What [`head_at`] reads in a git dir: what its HEAD names, and whether the git dir is a
/// linked worktree's.
#[derive(Debug, PartialEq, Eq)]
pub struct HeadAt {
    pub at: At,
    pub linked: bool,
}

/// The one reading of a git dir's HEAD and commondir (#2467), HEAD as [`head_line`] reads it. A
/// symbolic HEAD names its branch, born or not, with `refs/heads/` cut off, and a ref outside it
/// as written. A sha is a detached HEAD, cut to 7. A reftable repo's HEAD file names
/// `refs/heads/.invalid` whatever HEAD holds, so then, and only then, git is asked, by
/// [`reftable`] within `end`, and a ref outside `refs/heads` there is git's short form. A git
/// too old to read the repo, an unreadable HEAD or one of any other shape gives None: no label is
/// better than a false one. Linked when the git dir holds a `commondir` file, as git's
/// get_common_dir_noenv (setup.c) reads it, and None when that file is there but cannot be read.
/// A git past `end`, or whose wait failed, is that [`NotRun`].
pub fn head_at(gitdir: &str, end: Instant) -> Result<Option<HeadAt>, NotRun> {
    let g = Path::new(gitdir);
    let Some(line) = head_line(&g.join("HEAD")) else { return Ok(None) };
    let at = match line.strip_prefix("ref: ") {
        Some("refs/heads/.invalid") => {
            // --git-dir, so git takes the dir as named and safe.bareRepository=explicit
            // refuses no linked worktree of a bare repo
            let named = [format!("--git-dir={gitdir}")];
            match reftable(|a: &[&str]| run_by(gitdir, &named, None, a, end))? {
                Some(at) => at,
                None => return Ok(None),
            }
        }
        Some(r) => At::Branch(r.strip_prefix("refs/heads/").unwrap_or(r).to_string()),
        None if is_sha(&line) => At::Detached(line[..7].to_string()),
        None => return Ok(None),
    };
    let linked = match std::fs::read(g.join("commondir")) {
        Ok(_) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => return Ok(None),
    };
    Ok(Some(HeadAt { at, linked }))
}

/// The branch the folder `dir` is on, read from its repo's HEAD file with no git started, for the
/// prompt hook (#3064). None outside a repo, for a detached HEAD, which a rebase has while it runs,
/// for a HEAD that cannot be read, and in a reftable repo, whose HEAD file names no branch.
pub(crate) fn branch_at(dir: &str) -> Option<String> {
    let (_, gd) = super::activein::repo_at(dir)?;
    let line = head_line(&gd.join("HEAD"))?;
    let b = line.strip_prefix("ref: refs/heads/")?;
    (!b.is_empty() && b != ".invalid").then(|| b.to_string())
}

/// The project of a pane whose program was started in `dir`, as the path two panes of one project share
/// ([`Project::path`](crate::panel::project::Project::path)), read with no git started (#3064, #3110): its
/// repo's git folder, which all worktrees share, else the folder. None for a folder that is not on disk.
/// [`project::name`](crate::panel::project::name) says its name, which two projects can share.
pub(crate) fn project_at(dir: &str) -> Option<String> {
    if !super::workdir::holds(dir) {
        return None;
    }
    let common = super::activein::repo_at(dir).map(|(_, gd)| {
        // a linked worktree's git dir names the shared one, from itself, as git's get_common_dir_noenv reads it
        std::fs::read_to_string(gd.join("commondir")).map_or(gd.clone(), |c| gd.join(c.trim_end()))
    });
    let path = common.unwrap_or_else(|| dir.into());
    Some(std::fs::canonicalize(&path).unwrap_or(path).display().to_string())
}

/// A reftable repo's HEAD, from git as `run` runs it (#2467): the branch gitsafe's
/// [`branch_said`] reads from [`BRANCH`], and on its detached HEAD (exit 1 alone) the commit
/// [`head`] reads, cut to 7. None for any other answer. Why git gave none comes back as it is.
fn reftable<E>(run: impl Fn(&[&str]) -> Result<(Option<i32>, Vec<u8>), E>) -> Result<Option<At>, E> {
    let said = match run(&BRANCH[..])? {
        (Some(0), out) => Ok(String::from_utf8_lossy(&out).into_owned()),
        (code, _) => Err((code, String::new())),
    };
    Ok(match branch_said(said) {
        Ok(OnBranch::Named(b)) => Some(At::Branch(b)),
        Ok(OnBranch::Detached) => match head(&run)? {
            Head::Commit(sha) => Some(At::Detached(sha[..7].to_string())),
            _ => None,
        },
        _ => None,
    })
}

/// The status bar's branch label for a pane whose folder is `dir` (#2467), the shape the bar
/// has always shown: the branch, or `@` and a detached HEAD's 7, cut to 24
/// characters, or in a linked worktree that cut to 20, a space, `⑂` and the worktree's name, the
/// git dir's last part, cut to 14. The repo is the one `dir` walks up to with no fork
/// ([`super::activein::repo_at`]), and its HEAD is [`head_at`]'s within `end`. None outside a
/// repo, and for a HEAD that cannot be read or names an empty branch, or git past `end`.
pub fn bar_label(dir: &str, end: Instant) -> Option<String> {
    let (_, gd) = super::activein::repo_at(dir)?;
    // built from `dir` and a `.git` file read as UTF-8, so always UTF-8: the ? is the type's
    let gd = gd.to_str()?;
    let h = head_at(gd, end).ok()??;
    let at = match h.at {
        At::Branch(b) => b,
        At::Detached(s) => "@".to_string() + &s,
    };
    if at.is_empty() {
        return None;
    }
    let cut = |s: &str, n: usize| s.chars().take(n).collect::<String>();
    Some(if h.linked {
        format!("{} ⑂{}", cut(&at, 20), cut(base(gd), 14))
    } else {
        cut(&at, 24)
    })
}

/// The row's `loc` (#312): `repo⑂branch`, plus ` · wt name` in a linked
/// worktree, where repo is the project's name ([`crate::panel::project::name`]), from the
/// absolute `common`; a detached HEAD is `@` and its short sha. What HEAD names and
/// whether the worktree is linked are [`head_at`]'s (#2467).
/// A `--separate-git-dir` repo is named after that storage dir, and a bare one after its folder.
pub fn loc_of(top: &str, common: &str, head: &HeadAt) -> String {
    if top.is_empty() {
        return String::new();
    }
    let at = match &head.at {
        At::Branch(b) => b.clone(),
        At::Detached(s) => format!("@{s}"),
    };
    let repo = crate::panel::project::name(common);
    if !head.linked {
        return format!("{repo}⑂{at}");
    }
    format!("{repo}⑂{at}{WT}{}", base(top))
}

/// `loc` split at its worktree suffix. The suffix only counts when the part
/// before it has a mark, so a repo named with ` · wt ` alone still reads; one
/// whose name holds both ` · wt ` and `⑂` is ambiguous, and may split wrong.
fn head_of(loc: &str) -> (&str, &str) {
    match loc.rsplit_once(WT) {
        Some((h, w)) if h.contains('⑂') => (h, w),
        _ => (loc, ""),
    }
}

/// The branch half of `repo⑂branch`, split at the last mark before any
/// worktree suffix; empty outside a repo.
pub fn branch(loc: &str) -> &str {
    head_of(loc).0.rsplit_once('⑂').map_or("", |(_, b)| b)
}

/// The repo half of `repo⑂branch`, before the last mark ahead of any
/// worktree suffix; empty outside a repo.
pub fn repo(loc: &str) -> &str {
    head_of(loc).0.rsplit_once('⑂').map_or("", |(r, _)| r)
}

/// The linked worktree's name, empty in a main checkout or outside a repo.
pub fn worktree(loc: &str) -> &str {
    head_of(loc).1
}
