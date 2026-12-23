//! The board's per-agent git facts (#253): which repo each pane works in, its
//! branch and its diff stat. Runs on a thread the fetch starts, never on the
//! render path. [`scan`] makes one diff scan per distinct repo root among the
//! paths it is given, at most `PARALLEL` git processes in flight (the old
//! `COCKPIT_FLEET_PARALLEL=8`). The board runs [`locate_then_count`] instead,
//! one diff scan per folder, so a slow repo holds up no other (#2363), and its
//! repo and branch land before its counts.
use super::gitsafe::{NoStat, NotRun, PROBE_WAIT, Stat, is_sha, run_by, tree_stat};
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

pub const PARALLEL: usize = 8;

/// `loc_of`'s `repo⑂branch[ · wt name]`, the `±` string and the repo root;
/// all empty outside a repo. A folder whose git dirs do not resolve (#2094), or
/// whose rev-parse answer [`parse`] refuses (#2328), has an empty loc and root,
/// and [`UNRESOLVED`] for its `±` string.
pub type Facts = (String, String, String);

/// The `±` string, and the stat the row shows, of a folder in a repo whose git
/// dir or common dir, as rev-parse printed them, does not resolve (#2094): one
/// removed after rev-parse answered, say. Or whose rev-parse answer has a shape
/// [`parse`] refuses, as a newline in a printed path gives (#2328). Which repo
/// the folder is in, and whether it is a linked worktree, then are not known, so
/// the row names no repo and no branch, and no diff scan runs for it.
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
    /// a relative path, or one outside a repo
    NoRepo,
    /// in a repo whose git dir or common dir does not resolve, or whose
    /// rev-parse answer [`parse`] refuses ([`UNRESOLVED`])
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
    Done(Facts, Duration),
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
    C: Fn(&str, &str) -> String + Sync,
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
                            None => land(d, Landing::Done(at.facts(""), took)),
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
                    let pm = count(&root, &gitdir);
                    land(d, Landing::Done(at.facts(&pm), took + t.elapsed()));
                }
            });
        }
    });
}

/// Where one absolute path is, from one rev-parse fork: its root, the git dir
/// as rev-parse printed it, and the row's `loc` ([`loc_of`]).
/// [`Located::Unresolved`] when the git dir or the common dir does not resolve
/// ([`real`]), as the repo and the worktree are not known then (#2094), and when
/// rev-parse answered but [`parse`] refused the answer's shape: the fields are
/// not known then either (#2328). [`Located::NoRepo`] for a relative path, or
/// outside a repo, where rev-parse prints nothing. [`Located::TimedOut`] past
/// [`PROBE_WAIT`] (#2367), [`Located::WaitFailed`] when the wait for it failed (#2459).
pub(crate) fn probe(p: &str) -> Located {
    // #452: a relative path, or none, would describe the board's own tree
    if !Path::new(p).is_absolute() {
        return Located::NoRepo;
    }
    let args = [
        "rev-parse",
        "--show-toplevel",
        "--absolute-git-dir",
        "--git-common-dir",
        "HEAD",
        "--abbrev-ref",
        "HEAD",
    ];
    let out = match run_by(p, &[], None, &args, Instant::now() + PROBE_WAIT) {
        Ok((_, out)) => out,
        Err(NotRun::Late) => return Located::TimedOut,
        Err(NotRun::WaitFailed(_)) => return Located::WaitFailed,
    };
    let out = String::from_utf8_lossy(&out);
    let Some([root, gd, common, head, sha]) = parse(&out) else {
        return if out.is_empty() { Located::NoRepo } else { Located::Unresolved };
    };
    match real(p, &gd).zip(real(p, &common)) {
        Some((git_dir, common)) => Located::Repo {
            loc: loc_of(&root, &git_dir, &common, &head, &sha),
            root,
            gitdir: gd,
        },
        None => Located::Unresolved,
    }
}

/// The diff stat as the row shows it: `+a -d`, `clean`, `no repo`,
/// [`UNRESOLVED`], [`GIT_SLOW`], [`GIT_TIMED_OUT`], [`GIT_UNWAITED`], blank for [`GIT_PENDING`],
/// or `?N new` when untracked files are all there is. `pm` is `Pane.pm`.
pub fn stat_text(loc: &str, pm: &str) -> String {
    if pm == UNRESOLVED {
        return UNRESOLVED.into();
    }
    if pm == GIT_TIMED_OUT {
        return GIT_TIMED_OUT.into();
    }
    if pm == GIT_SLOW {
        return GIT_SLOW.into();
    }
    if pm == GIT_UNWAITED {
        return GIT_UNWAITED.into();
    }
    if pm == GIT_PENDING {
        return String::new();
    }
    if loc.is_empty() {
        return "no repo".into();
    }
    if pm.is_empty() || pm == "clean" {
        return if pm.is_empty() { "?".into() } else { pm.into() };
    }
    let (counts, new) = pm.split_once("  ").unwrap_or((pm, ""));
    let new = new.trim();
    if counts == "+0 -0" && !new.is_empty() {
        return new.into();
    }
    if new.is_empty() { counts.into() } else { format!("{counts} {new}") }
}

/// What a linked worktree's `loc` carries after the branch.
const WT: &str = " · wt ";

/// The rev-parse lines as `[root, git dir, common dir, branch, sha]`, from one
/// of two shapes only (#2328): a newline inside a printed path adds a line and
/// shifts every field after it, and no rev-parse flag quotes the paths. A born
/// HEAD gives exactly five lines, the fourth a full sha ([`is_sha`]). An unborn
/// HEAD stops rev-parse after it echoes the word: exactly four lines, the last
/// `HEAD`, and no sha. Any other answer is None, four lines with another last
/// line too (git < 2.25 can skip the toplevel).
fn parse(out: &str) -> Option<[String; 5]> {
    let l: Vec<&str> = out.lines().collect();
    let (head, sha) = match l.len() {
        5 if is_sha(l[3]) => (l[4], l[3]),
        4 if l[3] == "HEAD" => (l[3], ""),
        _ => return None,
    };
    Some([l[0], l[1], l[2], head, sha].map(String::from))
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

/// The row's `loc` (#312): `repo⑂branch`, plus ` · wt name` in a linked
/// worktree, where repo is the main checkout's (or a bare repo's) name; a
/// detached HEAD is `@` and its short sha. `gitdir` and `common` are absolute.
/// A worktree of a `--separate-git-dir` repo is named after that storage dir.
pub fn loc_of(top: &str, gitdir: &str, common: &str, head: &str, sha: &str) -> String {
    if top.is_empty() {
        return String::new();
    }
    let at = match (head, sha.get(..7).unwrap_or(sha)) {
        ("HEAD", s) if !s.is_empty() => format!("@{s}"),
        (h, _) => h.to_string(),
    };
    if gitdir == common {
        return format!("{}⑂{at}", base(top));
    }
    let repo = match common.trim_end_matches('/').strip_suffix("/.git") {
        Some(main) => base(main),
        None => {
            let b = base(common);
            b.strip_suffix(".git").filter(|r| !r.is_empty()).unwrap_or(b)
        }
    };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stat_reads_like_prefix_r_did() {
        let t = |loc, pm| stat_text(loc, pm);
        assert_eq!(t("", ""), "no repo");
        assert_eq!(t("r⑂main", "clean"), "clean");
        assert_eq!(t("r⑂main", "+4 -1"), "+4 -1");
        assert_eq!(t("r⑂main", "+0 -0  ?2 new"), "?2 new");
        assert_eq!(t("r⑂main", "+4 -0  ?3 new"), "+4 -0 ?3 new");
        assert_eq!(t("r⑂main", ""), "?");
        assert_eq!(t("", UNRESOLVED), "unresolved", "#2094: no loc, and not no repo");
    }

    #[test]
    fn a_folder_whose_scan_outlived_the_wait_reads_git_slow() {
        assert_eq!(stat_text("", GIT_SLOW), "git slow", "#2363: no loc, and not no repo");
        assert_eq!(stat_text("r⑂main", GIT_SLOW), "git slow", "rev-parse answered, the counts did not");
    }

    /// #2367: a folder whose git ran past its limit says so, with or without a loc, and its
    /// rev-parse's timeout gives it no loc; a diff count past its limit reads so, one that
    /// failed reads empty.
    #[test]
    fn a_folder_whose_git_timed_out_reads_git_timed_out() {
        let s = String::from;
        assert_eq!(stat_text("", GIT_TIMED_OUT), "git timed out", "no loc, and not no repo");
        assert_eq!(stat_text("r⑂main", GIT_TIMED_OUT), "git timed out");
        assert_eq!(Located::TimedOut.facts("clean"), (s(""), s(GIT_TIMED_OUT), s("")));
        assert_eq!(Located::TimedOut.repo(), None);
        assert_eq!(pm_of(Err(NoStat::TimedOut)), GIT_TIMED_OUT);
        assert_eq!(pm_of(Err(NoStat::Failed)), "");
        assert_eq!(pm_of(Ok((1, 0, 0, s("+1 -0")))), "+1 -0");
    }

    /// #2459: a folder whose git could not be waited for says so, with or without a loc, and not
    /// "no repo"; a folder with no loc and a stale `±` still reads "no repo".
    #[test]
    fn a_folder_whose_wait_failed_reads_git_wait_failed() {
        let s = String::from;
        assert_eq!(Located::WaitFailed.facts("clean"), (s(""), s(GIT_UNWAITED), s("")));
        assert_eq!(stat_text("", GIT_UNWAITED), "git wait failed", "no loc, and not no repo");
        assert_eq!(stat_text("r⑂main", GIT_UNWAITED), "git wait failed");
        assert_eq!(Located::WaitFailed.repo(), None);
        assert_eq!(pm_of(Err(NoStat::WaitFailed(s("git could not be waited for: x")))), GIT_UNWAITED);
        assert_eq!(stat_text("", "clean"), "no repo");
    }

    #[test]
    fn a_folder_whose_scan_is_young_reads_blank() {
        assert_eq!(stat_text("", GIT_PENDING), "", "no loc, and not no repo");
        assert_eq!(stat_text("r⑂main", GIT_PENDING), "", "rev-parse answered, the counts did not");
    }

    #[test]
    fn a_placed_folder_gives_its_facts() {
        let s = String::from;
        let repo = Located::Repo {
            root: s("/r"),
            gitdir: s("/r/.git"),
            loc: s("r⑂main"),
        };
        assert_eq!(repo.facts("clean"), (s("r⑂main"), s("clean"), s("/r")));
        assert_eq!(repo.repo(), Some(("/r", "/r/.git")));
        assert_eq!(Located::Unresolved.facts("clean"), (s(""), s(UNRESOLVED), s("")));
        assert_eq!(Located::NoRepo.facts("clean"), Facts::default());
        assert_eq!((Located::Unresolved.repo(), Located::NoRepo.repo()), (None, None));
    }

    #[test]
    fn the_branch_is_what_follows_the_mark() {
        assert_eq!(branch("api⑂feat/x"), "feat/x");
        assert_eq!(branch(""), "");
        // a repo directory named with the mark: the branch is what follows the last one
        assert_eq!(branch("a⑂b⑂main"), "main");
    }

    const SHA: &str = "1b94824e58760c4d8308732ec959978728b96452";

    #[test]
    fn a_main_checkout_reads_repo_and_branch() {
        assert_eq!(loc_of("/x/api", "/x/api/.git", "/x/api/.git", "main", SHA), "api⑂main");
    }

    #[test]
    fn a_linked_worktree_names_the_main_repo_and_the_worktree() {
        let l = loc_of("/x/w1", "/x/m/.git/worktrees/w1", "/x/m/.git", "feat", SHA);
        assert_eq!(l, "m⑂feat · wt w1");
    }

    #[test]
    fn a_worktree_of_a_bare_repo_drops_the_dot_git() {
        let l = loc_of("/x/bw", "/x/b.git/worktrees/bw", "/x/b.git", "main", SHA);
        assert_eq!(l, "b⑂main · wt bw");
    }

    #[test]
    fn a_detached_head_reads_as_its_short_sha() {
        assert_eq!(loc_of("/x/api", "/x/api/.git", "/x/api/.git", "HEAD", SHA), "api⑂@1b94824");
        let l = loc_of("/x/w1", "/x/m/.git/worktrees/w1", "/x/m/.git", "HEAD", SHA);
        assert_eq!(l, "m⑂@1b94824 · wt w1");
    }

    #[test]
    fn an_unborn_branch_has_no_sha_and_keeps_head() {
        assert_eq!(loc_of("/x/e", "/x/e/.git", "/x/e/.git", "HEAD", ""), "e⑂HEAD");
    }

    #[test]
    fn odd_shapes_never_panic() {
        assert_eq!(loc_of("", "", "", "", ""), "");
        assert_eq!(loc_of("/x/api", "/x/api/.git", "/x/api/.git", "HEAD", "1b9"), "api⑂@1b9");
    }

    #[test]
    fn rev_parse_output_reads_born_unborn_and_broken() {
        let born = format!("/x/m\n/x/m/.git\n.git\n{SHA}\nmain\n");
        assert_eq!(parse(&born), Some(["/x/m", "/x/m/.git", ".git", "main", SHA].map(String::from)));
        // rev-parse dies at an unborn HEAD after echoing the word: four lines
        let unborn = "/x/e\n/x/e/.git\n.git\nHEAD\n";
        let want = ["/x/e", "/x/e/.git", ".git", "HEAD", ""];
        assert_eq!(parse(unborn), Some(want.map(String::from)));
        assert_eq!(parse("/x/m\n/x/m/.git\n"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn four_lines_are_unborn_only_when_the_last_is_head() {
        // git < 2.25 in a bare repo prints no toplevel line and carries on
        assert_eq!(parse(&format!("/x/b.git\n.\n{SHA}\nmain\n")), None);
    }

    #[test]
    fn a_born_answer_with_a_newline_in_a_path_is_no_facts() {
        // #2328: the common dir "/c\n<40 hex digits>" takes two lines, so the fourth
        // line looks like a sha and only the count of six refuses the answer
        assert_eq!(parse(&format!("/x/w\n/x/w/.git\n/c\n{SHA}\n{SHA}\nmain\n")), None);
    }

    #[test]
    fn an_unborn_answer_with_a_newline_in_a_path_is_no_facts() {
        // #2328: the toplevel "/x/a\nb" takes two lines, which gives an unborn
        // HEAD's answer the five lines of a born one; its fourth is no sha
        assert_eq!(parse("/x/a\nb\n/g/s.git\n/g/s.git\nHEAD\n"), None);
    }

    /// #2328: in a repo whose folder is named "a\nb", rev-parse's fields shift,
    /// and the shifted git dir `b` (a subfolder) and common dir (the sibling `a`)
    /// both resolve, so only the answer's shape shows it is not the repo's facts.
    #[test]
    fn a_newline_in_the_toplevel_reads_unresolved_not_a_shifted_repo() {
        let d = std::env::temp_dir().join(format!("cockpit-2328-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let top = d.join("a\nb");
        std::fs::create_dir_all(d.join("a")).unwrap();
        std::fs::create_dir_all(top.join("b")).unwrap();
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .arg("-C")
                .arg(&top)
                .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
                .args(args)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .status()
                .is_ok_and(|s| s.success())
        };
        let made = git(&["init", "-q", "-b", "main"]) && git(&["commit", "-q", "--allow-empty", "-m", "i"]);
        let got = made.then(|| probe(&top.display().to_string()).facts("clean"));
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(got, Some((String::new(), UNRESOLVED.into(), String::new())));
    }

    #[test]
    fn a_relative_dir_resolves_against_the_path_not_the_cwd() {
        let d = std::env::temp_dir().join(format!("cockpit-fleet-real-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join(".git")).unwrap();
        std::fs::create_dir_all(d.join("sub")).unwrap();
        let sub = d.join("sub").display().to_string();
        let want = std::fs::canonicalize(d.join(".git")).unwrap().display().to_string();
        let got = (real(&sub, "../.git"), real(&sub, &want), real(&sub, "../nope"));
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(got, (Some(want.clone()), Some(want), None));
    }

    #[test]
    fn the_repo_is_what_precedes_the_branch() {
        assert_eq!(repo("m⑂feat · wt w1"), "m");
        assert_eq!(repo("a⑂b⑂main"), "a⑂b");
        assert_eq!(repo("api⑂main"), "api");
        assert_eq!(repo(""), "");
    }

    #[test]
    fn the_branch_leaves_the_worktree_suffix_behind() {
        assert_eq!(branch("m⑂feat · wt w1"), "feat");
        assert_eq!(branch("m⑂@1b94824 · wt w1"), "@1b94824");
        // the worktree's own name may carry the mark
        assert_eq!(branch("m⑂feat · wt a⑂b"), "feat");
        // a repo named like the suffix, outside any worktree
        assert_eq!(branch("a · wt b⑂main"), "main");
    }

    #[test]
    fn the_worktree_is_what_follows_the_suffix() {
        assert_eq!(worktree("m⑂feat · wt w1"), "w1");
        assert_eq!(worktree("m⑂feat · wt a⑂b"), "a⑂b");
        assert_eq!(worktree("api⑂main"), "");
        assert_eq!(worktree("a · wt b⑂main"), "");
        assert_eq!(worktree(""), "");
    }

    #[test]
    fn par_map_keeps_order_and_never_runs_more_than_the_cap() {
        let (now, peak) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let items: Vec<usize> = (0..40).collect();
        let out = par_map(&items, |&i| {
            let n = now.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(n, Ordering::SeqCst);
            for _ in 0..200 {
                std::thread::yield_now();
            }
            now.fetch_sub(1, Ordering::SeqCst);
            i * 2
        });
        assert_eq!(out, items.iter().map(|i| i * 2).collect::<Vec<_>>());
        assert!(peak.load(Ordering::SeqCst) <= PARALLEL);
    }

    #[test]
    fn a_big_fleet_gets_eight_workers_and_a_small_one_gets_one_each() {
        assert_eq!((workers(0), workers(3), workers(8), workers(50)), (0, 3, 8, 8));
    }

    #[test]
    fn par_map_of_nothing_is_nothing() {
        assert!(par_map::<u8, u8>(&[], |&x| x).is_empty());
    }

    /// git in `dir` with no user config: its stdout when it exits 0.
    fn git_out(dir: &Path, args: &[&str]) -> Option<String> {
        let o = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .ok()?;
        o.status
            .success()
            .then(|| String::from_utf8_lossy(&o.stdout).trim_end().to_string())
    }

    /// A fresh empty folder under the temp dir for one row, named for it.
    fn fresh(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("cockpit-2467-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// #2467: an unborn HEAD names its branch, read from HEAD, where rev-parse's --abbrev-ref gave
    /// the word HEAD.
    #[test]
    fn an_unborn_repo_reads_its_branch() {
        let d = fresh("unborn");
        let made = git_out(&d, &["init", "-q", "-b", "main"]).is_some();
        let loc = made.then(|| probe(&d.display().to_string()).facts("").0);
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(loc.as_deref().map(branch), Some("main"));
    }

    /// #2467: a reftable repo's HEAD file names refs/heads/.invalid whatever HEAD holds, so its
    /// branch, and a detached HEAD's sha, come from git. A git that cannot make one skips.
    #[test]
    fn a_reftable_repo_reads_its_branch_and_detached_sha_from_git() {
        let d = fresh("reftable");
        if git_out(&d, &["init", "-q", "-b", "main", "--ref-format=reftable"]).is_none() {
            std::fs::remove_dir_all(&d).unwrap();
            eprintln!("SKIP: this git cannot make a reftable repo (git init --ref-format=reftable)");
            return;
        }
        let top = d.display().to_string();
        let file = std::fs::read_to_string(d.join(".git/HEAD")).unwrap_or_default();
        let made = git_out(&d, &["commit", "-q", "--allow-empty", "-m", "i"]).is_some();
        let sha = git_out(&d, &["rev-parse", "HEAD"]).unwrap_or_default();
        let on = branch(&probe(&top).facts("").0).to_string();
        let detached = git_out(&d, &["checkout", "-q", "--detach"]).is_some();
        let off = branch(&probe(&top).facts("").0).to_string();
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!((file.trim_end(), made, detached), ("ref: refs/heads/.invalid", true, true));
        assert_eq!((on.as_str(), off), ("main", format!("@{}", sha.get(..7).unwrap_or("none"))));
    }
}
