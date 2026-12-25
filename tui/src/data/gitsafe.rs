//! The one list of flags that keeps a repo's own config from running as the
//! user, and the diff count built on it (#199).
use std::cell::UnsafeCell;
use std::ffi::{OsStr, OsString};
use std::fs::{DirBuilder, File};
use std::hash::{BuildHasher, RandomState};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Once;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// The board runs git in every agent's repo, and the agent owns that repo's
/// config: nothing it planted there may run as the user. The protocol pin
/// stops a lazy fetch on git < 2.44, which ignores GIT_NO_LAZY_FETCH.
pub const SAFE: [&str; 23] = [
    "--no-optional-locks",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "core.pager=cat",
    "-c",
    "log.showSignature=false",
    "-c",
    "protocol.allow=never",
    "-c",
    "protocol.file.allow=never",
    "-c",
    "protocol.ssh.allow=never",
    "-c",
    "protocol.git.allow=never",
    "-c",
    "protocol.http.allow=never",
    "-c",
    "protocol.https.allow=never",
    "-c",
    "protocol.ext.allow=never",
];

/// What an inherited environment points git at instead of the repo `-C dir` is
/// in: a dotfiles setup's GIT_DIR, say, or an object store or attributes tree
/// that is not the repo's (#683). A missing object dir is no repo at all, and an
/// attribute source that is no rev makes every diff fatal. GIT_CEILING_DIRECTORIES
/// stays: it can only stop the search lower. GIT_ALTERNATE_OBJECT_DIRECTORIES
/// stays: it only adds stores to read, and an object's id fixes its content.
/// GIT_NAMESPACE stays: it scopes refs for a transport, not a local rev lookup.
/// Replacement refs follow the same rule as GIT_DIR (#730): git's default view
/// of the repo, whatever replacement setting the environment inherited. So
/// GIT_REPLACE_REF_BASE goes, which would count a blob HEAD stores as the one a
/// ref under that base names, and GIT_NO_REPLACE_OBJECTS goes, which would stop
/// the repo's own `refs/replace/` from applying.
/// scripts/lib/git-env.sh's GIT_ENV_STRIP copies this list and [`PATHSPEC`] for the
/// shell commands, and tui/tests/gitsafe_env.rs pins the copy.
pub const REDIRECT: [&str; 8] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ATTR_SOURCE",
    "GIT_REPLACE_REF_BASE",
    "GIT_NO_REPLACE_OBJECTS",
];

/// What an inherited environment changes every pathspec's meaning with (#673):
/// LITERAL reads `:(literal)A` as a file of that name, ICASE has it match `a`
/// too, and GLOB with NOGLOB makes git refuse any pathspec at all.
pub const PATHSPEC: [&str; 4] = [
    "GIT_LITERAL_PATHSPECS",
    "GIT_GLOB_PATHSPECS",
    "GIT_NOGLOB_PATHSPECS",
    "GIT_ICASE_PATHSPECS",
];

/// A full object name, SHA-1 or SHA-256, lowercase.
pub(crate) fn is_sha(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && crate::panel::changes::is_hex(s)
}

/// What git says of a repo's HEAD, as [`head`] reads it (#2277).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Head {
    /// HEAD's sha.
    Commit(String),
    /// No commit yet: git's exit 1.
    Unborn,
    /// Any other exit, git never ran, or an answer that is no sha.
    Failed,
}

/// Whether a repo has a commit yet, the one reading of it (#2277). `run` runs git
/// in the repo with the args it is given and hands back its exit code and stdout,
/// as [`run_by`] does, or why it has none (past the caller's budget, say), which comes
/// back as it is. With -q, git v2.53.0 exits 1 for a HEAD that does not resolve:
/// builtin/rev-parse.c:1150-1162 calls die_no_single_rev(quiet), which exits 1
/// when quiet (:580-586), while die() exits 128 (usage.c:82-87). Checked with git
/// 2.53.0: an unborn repo gives 1.
///
/// One other place tells an unborn repo from git output and stays as it is:
/// capture's `git status --branch` header "No commits yet on X" is only shown as
/// "X (no commits yet)", and decides nothing. The board's `loc` needs no telling:
/// `fleet::head_at` reads the branch from HEAD, born or not (#2467).
pub(crate) fn head<E>(run: impl FnOnce(&[&str]) -> Result<(Option<i32>, Vec<u8>), E>) -> Result<Head, E> {
    let (code, out) = run(&["rev-parse", "--verify", "-q", "HEAD"])?;
    let out = String::from_utf8_lossy(&out);
    let sha = out.trim();
    Ok(match code {
        Some(0) if is_sha(sha) => Head::Commit(sha.to_string()),
        Some(1) => Head::Unborn,
        _ => Head::Failed,
    })
}

/// The git of every read here: the [`REDIRECT`] and [`PATHSPEC`] variables gone, [`SAFE`]
/// before `extra` and `args`, no stdin and no transport. Its stderr is the caller's choice.
/// On an `index` copy it also keeps the copy whole.
fn command<S: AsRef<OsStr>>(dir: &str, extra: &[String], index: Option<&Path>, args: &[S]) -> Command {
    let mut c = Command::new("git");
    for v in REDIRECT.iter().chain(&PATHSPEC) {
        c.env_remove(v);
    }
    c.arg("-C").arg(dir).args(SAFE);
    if let Some(i) = index {
        // A copy git splits gets its shared part written into the repo's git
        // dir, not beside the copy (#2388). A sparse index copy is written
        // full (git-config(1), index.sparse), since add -N in git before 2.56
        // can crash collapsing an intent-to-add entry in a sparse folder
        // (#2412). The real index never gets these flags, so a write leaves a
        // user's split index split and a sparse index sparse. copy_git in
        // scripts/lib/git.sh is this rule's shell half.
        c.env("GIT_INDEX_FILE", i)
            .args(["-c", "core.splitIndex=false", "-c", "index.sparse=false"]);
    }
    c.args(extra)
        .args(args)
        .stdin(Stdio::null())
        // a partial clone's missing blob would run the repo's remote.*.uploadpack
        .env("GIT_NO_LAZY_FETCH", "1")
        // and on git < 2.44, which ignores that: no transport at all, a remote helper included
        .env("GIT_ALLOW_PROTOCOL", "");
    // a unit test compares with git run on no user or system config: the
    // runner's core.excludesFile must not hide a file from one side only
    #[cfg(test)]
    c.env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1");
    c
}

/// #2367: how long one quick read waits for git: the fleet's rev-parse ([`probe`]), the branch
/// popup's reads ([`git_said`]) and the filter-config read before a write ([`no_filters`]). The hook
/// path's rev-parse took about 18 ms on a repo on a Windows drive under WSL2 (#2367). Past 2 s,
/// as for tmux ([`TMUX_WAIT`]), git is stuck, not slow.
///
/// [`probe`]: super::fleet::probe
/// [`TMUX_WAIT`]: super::TMUX_WAIT
pub(crate) const PROBE_WAIT: Duration = Duration::from_secs(2);

/// #2367: how long one diff count ([`tree_stat`]) waits for all of its git together. The
/// same repo's count took about 5.3 s in all (#2363); 20 s is about four times that, and the
/// fleet's longest life of a dir's facts (`GIT_TTL_MAX`, data.rs). The branch popup's graph of
/// a branch, a `git log` that walks history, waits as long.
pub const SCAN_WAIT: Duration = Duration::from_secs(20);

/// Why [`run_by`] has no exit to give.
#[derive(Debug, PartialEq)]
pub enum NotRun {
    /// git ran past its deadline and was killed with its group (#2367).
    Late,
    /// The wait for git's exit failed, in [`unwaited`]'s words (#2459).
    ///
    /// [`unwaited`]: crate::panel::capture::unwaited
    WaitFailed(String),
}

/// The words every reader says a git past its limit in (#2367): the board's diff count, the
/// info screen, `msg who`, the branch popup and a write's filter-config read.
pub(crate) fn timed_out(wait: Duration) -> String {
    format!("git timed out after {} s", wait.as_secs())
}

/// The one way a read here runs git (#2367): [`command`]'s git, stderr dropped, started by
/// [`bounded`] in a process group of its own, and killed with that group past `end`
/// ([`ended`]). Its exit code, `None` for a signal, and stdout as git wrote it, so a path need
/// not be UTF-8. A git that never started is `(None, [])`. A git whose wait failed is
/// [`NotRun::WaitFailed`], never a timeout (#2459).
///
/// [`bounded`]: crate::panel::capture::bounded
/// [`ended`]: crate::panel::capture::ended
pub(crate) fn run_by<S: AsRef<OsStr>>(
    dir: &str,
    extra: &[String],
    index: Option<&Path>,
    args: &[S],
    end: Instant,
) -> Result<(Option<i32>, Vec<u8>), NotRun> {
    use crate::panel::capture::{ErrOut, Unended, bounded, ended, unwaited};
    let Ok(g) = bounded(command(dir, extra, index, args), ErrOut::Null) else {
        return Ok((None, vec![]));
    };
    match ended(g, end) {
        Ok((st, out, _)) => Ok((st.code(), out)),
        Err(Unended::Late) => Err(NotRun::Late),
        Err(Unended::WaitFailed(e)) => Err(NotRun::WaitFailed(unwaited("git", &e))),
    }
}

/// What a read that says why it failed returns. `Ok` is the stdout of a git that exited 0.
/// `Err((Some(code), stderr))` is a git that exited with `code`. `Err((None, why))` is a git that
/// did not exit by itself: `why` is the error of one that could not start, or names the signal
/// that ended it.
pub(crate) type Said = Result<String, (Option<i32>, String)>;

/// `args` in `dir` as every read here runs them ([`command`]), with git's own words when it
/// fails (#1575), within [`PROBE_WAIT`] (#2367).
pub(crate) fn git_said(dir: &str, args: &[&str]) -> Said {
    git_said_within(dir, args, PROBE_WAIT)
}

/// [`git_said`] within `wait`: the branch popup's graph waits [`SCAN_WAIT`] (#2582).
pub(crate) fn git_said_within(dir: &str, args: &[&str], wait: Duration) -> Said {
    said(command(dir, &[], None, args), wait)
}

/// git's words, in C, for a folder in no repository.
const NOT_A_REPO: &str = "fatal: not a git repository";

/// Whether a failed [`Said`] git said its folder is in no repository: git's fatal errors exit
/// 128, and this one opens a line with [`NOT_A_REPO`].
pub(crate) fn no_repo(code: Option<i32>, err: &str) -> bool {
    code == Some(128) && err.lines().any(|l| l.starts_with(NOT_A_REPO))
}

/// Whether `dir` or a folder above it holds a `.git`, a file, a folder or a symlink even when it
/// dangles, up to the first ceiling of GIT_CEILING_DIRECTORIES (#2572). A port, step for step, of
/// scripts/lib/review-diff.sh's `git_entry_above`, so the info screen reads git's 128 as
/// tmux-review does: no exit code or output of git's tells "no repo" from "a repo git refused or
/// cannot read", and a `.git` on the walk says the second. Both sides are physical paths, as
/// git's are. The shell resolves `dir` with `cd -P`, whose chdir needs search permission on the
/// folder itself. Here `dir` is canonicalized, and then `<dir>/.` must stat as a folder: the
/// `.` is looked up in the folder, which needs that same search permission (#2660). libc's
/// realpath drops a `.` without looking it up, so canonicalizing `<dir>/.` alone would not
/// check it. A `dir` that fails either step is `true`, as the shell's failed `cd -P` is. A
/// ceiling entry is resolved, and dropped when it is not absolute or does not resolve; after an
/// empty entry the later ones are taken as written, as git(1) says. The walk never goes up into
/// a ceiling. Each gap errs toward `true`, a repo git cannot read, as the shell's does:
/// [`no_repo`]'s words are the branch popup's rule, not this one.
pub(crate) fn git_entry_above(dir: &str) -> bool {
    let mut d = match std::fs::canonicalize(dir) {
        Ok(d) if d.join(".").is_dir() => d,
        _ => return true,
    };
    let var = std::env::var_os("GIT_CEILING_DIRECTORIES").unwrap_or_default();
    let (mut lit, mut ceil) = (false, Vec::new());
    for raw in var.as_bytes().split(|b| *b == b':') {
        let p = Path::new(OsStr::from_bytes(raw));
        if raw.is_empty() {
            lit = true;
        } else if p.is_absolute() {
            ceil.extend(if lit { Ok(p.to_path_buf()) } else { std::fs::canonicalize(p) });
        }
    }
    // one trailing `/` off each side, as the shell's `${c%/}`: `/` itself is then empty
    let bare = |p: &Path| {
        let b = p.as_os_str().as_bytes();
        b.strip_suffix(b"/").unwrap_or(b).to_vec()
    };
    loop {
        if d.join(".git").symlink_metadata().is_ok() {
            return true;
        }
        let Some(up) = d.parent() else {
            return false;
        };
        if ceil.iter().any(|c| bare(c.as_path()) == bare(up)) {
            return false;
        }
        d = up.to_path_buf();
    }
}

/// A failed [`Said`] git in one line: git's first line, or its exit code when that line is
/// empty, or the words of a git that did not exit by itself (#1575, #2582).
pub(crate) fn said_why(code: Option<i32>, err: &str) -> String {
    match code {
        Some(c) => err
            .lines()
            .next()
            .filter(|l| !l.is_empty())
            .map_or_else(|| format!("git exited {c}"), str::to_string),
        None => err.to_string(),
    }
}

/// The branch a folder's HEAD is on, as git answers [`BRANCH`].
#[derive(Debug, PartialEq)]
pub(crate) enum OnBranch {
    Named(String),
    Detached,
    NoRepo,
}

/// What `msg who` and the branch popup ask for the branch: HEAD's short name, quietly.
pub(crate) const BRANCH: [&str; 4] = ["symbolic-ref", "--quiet", "--short", "HEAD"];

/// The one reading of git's answer to [`BRANCH`] (#2582). The exit code decides, so a trace
/// variable that writes on stderr changes no answer. git-symbolic-ref(1) says of --quiet: "Do not
/// issue an error message if the `<name>` is not a symbolic ref but a detached HEAD; instead exit
/// with non-zero status silently". That status is 1 (builtin/symbolic-ref.c, and this file's
/// git_said test on real git), and git's fatal errors exit 128. So exit 1 is
/// [`OnBranch::Detached`], and [`no_repo`] is [`OnBranch::NoRepo`]. Any other failure is
/// [`said_why`]'s line.
pub(crate) fn branch_said(said: Said) -> Result<OnBranch, String> {
    match said {
        Ok(out) => Ok(OnBranch::Named(out.strip_suffix('\n').unwrap_or(&out).to_string())),
        Err((Some(1), _)) => Ok(OnBranch::Detached),
        Err((code, err)) if no_repo(code, &err) => Ok(OnBranch::NoRepo),
        Err((code, err)) => Err(said_why(code, &err)),
    }
}

/// [`git_said`] of a built command: in C over any locale it carries, so a caller may match
/// git's words. It runs as [`run_by`] does, and a git past `wait` is killed with its group
/// and said in [`timed_out`]'s words (#2367), and one whose wait failed in [`unwaited`]'s (#2459).
///
/// [`unwaited`]: crate::panel::capture::unwaited
fn said(mut c: Command, wait: Duration) -> Said {
    use crate::panel::capture::{ErrOut, Unended, bounded, ended, unwaited};
    c.env("LC_ALL", "C");
    let g = bounded(c, ErrOut::Piped).map_err(|e| (None, e.to_string()))?;
    let (st, out, err) = match ended(g, Instant::now() + wait) {
        Ok(ran) => ran,
        Err(Unended::Late) => return Err((None, timed_out(wait))),
        Err(Unended::WaitFailed(e)) => return Err((None, unwaited("git", &e))),
    };
    let text = |b: Vec<u8>| String::from_utf8_lossy(&b).into_owned();
    if st.success() {
        return Ok(text(out));
    }
    match st.code() {
        Some(code) => Err((Some(code), text(err))),
        None => Err((None, format!("git was killed by signal {}", st.signal().unwrap_or_default()))),
    }
}

/// The words for a git that [`run_by`] did not see end: past `wait` in [`timed_out`]'s, else
/// in [`unwaited`]'s (#2367).
///
/// [`unwaited`]: crate::panel::capture::unwaited
fn not_run(e: NotRun, wait: Duration) -> String {
    match e {
        NotRun::Late => timed_out(wait),
        NotRun::WaitFailed(why) => why,
    }
}

/// How many of [`SAFE`]'s entries a git that writes the work tree takes: all but the
/// protocol pins. A user's switch may lazy-fetch a partial clone's blobs; every read keeps
/// the pins.
pub const WRITE_SAFE: usize = 9;

/// The refusal for a repo whose filter driver name holds `=`, in `scripts/lib/git.sh`'s
/// words (#331): such a driver cannot be blanked by `-c`, so nothing that writes runs.
pub const REFUSAL: &str = "cockpit: refusing this repo: a git filter driver name contains '=' (see #331)";

/// The refusal for a repo whose filter driver name is not valid UTF-8, in
/// `scripts/lib/git.sh`'s words (#2887, #2896): no `-c` built from it could be trusted to
/// name the same driver, so nothing that writes runs.
pub const REFUSAL_UTF8: &str = "cockpit: refusing this repo: a git filter driver name is not valid UTF-8 (see #2887)";

/// A git that writes the work tree (a branch switch): [`SAFE`] up to [`WRITE_SAFE`],
/// every filter driver the repo names blanked ([`no_filters`]), no submodule checked
/// out, the [`REDIRECT`] and [`PATHSPEC`] variables gone, no prompt on the terminal the
/// popup holds. A submodule's own config names drivers [`no_filters`] never reads, and
/// `submodule.recurse` would have the switch check that submodule out (#1272). Either way
/// the text is git's own words (stderr, where `switch` says what it did, else
/// stdout); `Err` may also be [`REFUSAL`] or [`REFUSAL_UTF8`], or [`unread`]'s words when
/// the repo's filter config could not be read (#2538), or [`not_run`]'s when that read did not end (#2367). The write
/// itself has no time limit (#2367): a git killed in the middle of a write can leave
/// index.lock or a half-written index in the user's repo.
pub fn git_write(dir: &str, args: &[&str]) -> Result<String, String> {
    let drv = no_filters(dir).map_err(|e| match e {
        NoFilters::Planted => REFUSAL.to_string(),
        NoFilters::NotUtf8 => REFUSAL_UTF8.to_string(),
        NoFilters::Unread(code) => format!("cockpit: refusing this repo: {}", unread(code)),
        NoFilters::NotRun(why) => format!("cockpit: refusing this repo: {why}"),
    })?;
    let mut c = Command::new("git");
    for v in REDIRECT.iter().chain(&PATHSPEC) {
        c.env_remove(v);
    }
    c.arg("-C")
        .arg(dir)
        .args(&SAFE[..WRITE_SAFE])
        .args(["-c", "submodule.recurse=false"])
        .args(&drv)
        .args(args)
        .stdin(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0");
    let o = c.output().map_err(|e| format!("cockpit: could not run git: {e}"))?;
    let (err, out) = (String::from_utf8_lossy(&o.stderr), String::from_utf8_lossy(&o.stdout));
    let said = if err.trim().is_empty() { out } else { err };
    let said = said.trim_end().to_string();
    if o.status.success() { Ok(said) } else { Err(said) }
}

/// Filter drivers are named in config, so each one the repo defines is blanked
/// by name; an empty driver is no filter, and `required=false` keeps it legal.
/// [`filters_read`] of the repo's config read. A `root` that is not empty and no directory holds
/// no config to plant a driver, and git fails on it before it reads one: nothing to blank, and
/// the caller's git says why, as `scripts/lib/git.sh` does (#2538). An empty `root` is git's
/// current dir (git.c chdirs only for a non-empty `-C`), so it is read, within [`PROBE_WAIT`]
/// (#2367).
pub fn no_filters(root: &str) -> Result<Vec<String>, NoFilters> {
    if !root.is_empty() && !Path::new(root).is_dir() {
        return Ok(vec![]);
    }
    let end = Instant::now() + PROBE_WAIT;
    let (code, out) = run_by(root, &[], None, &FILTER_CONFIG, end).map_err(|e| NoFilters::NotRun(not_run(e, PROBE_WAIT)))?;
    filters_read(code, &out)
}

/// Why a repo's filter drivers cannot be blanked, so no git that could run one may start.
#[derive(Debug, PartialEq)]
pub enum NoFilters {
    /// A name holds `=`: git splits `-c` at the first one, so `filter.a=b.clean=` would set
    /// `filter.a` and leave the planted driver live (#331).
    Planted,
    /// A name is not valid UTF-8: read lossily it would be another name, and the real driver
    /// would stay live (#2896).
    NotUtf8,
    /// The config read ended any other way than exit 0 or 1, with this exit code, `None` for
    /// a signal or a git that never ran (#2538).
    Unread(Option<i32>),
    /// The config read did not end: past its wait, or its wait failed, in [`not_run`]'s words
    /// (#2367).
    NotRun(String),
}

/// The words for [`NoFilters::Unread`].
pub fn unread(code: Option<i32>) -> String {
    match code {
        Some(c) => format!("git config could not read the filter drivers (exit {c})"),
        None => "git config could not read the filter drivers (no exit code)".into(),
    }
}

/// The one reading of the repo's filter-config read ([`FILTER_CONFIG`]), from git config's exit
/// code and raw stdout (#2538): exit 0 names the drivers to blank ([`filter_flags`]), exit 1 is no
/// match and so no driver. Any other end leaves the drivers unknown, and the caller starts no
/// git that could run one: nothing a repo's config plants may run as the user.
pub fn filters_read(code: Option<i32>, out: &[u8]) -> Result<Vec<String>, NoFilters> {
    match code {
        Some(0) => filter_flags(out),
        Some(1) => Ok(vec![]),
        _ => Err(NoFilters::Unread(code)),
    }
}

/// The config read [`filter_flags`] parses, for a caller that runs git itself.
pub const FILTER_CONFIG: [&str; 4] = ["config", "-z", "--get-regexp", r"^filter\."];

/// The flags that blank every driver `out`, the output of `git config` run with
/// [`FILTER_CONFIG`], names, as [`filters_read`] takes it: its raw bytes, never a lossy
/// copy. [`NoFilters::Planted`] when a name holds `=`, [`NoFilters::NotUtf8`] when one is
/// not valid UTF-8.
pub fn filter_flags(out: &[u8]) -> Result<Vec<String>, NoFilters> {
    let mut names: Vec<&str> = vec![];
    for r in out.split(|b| *b == 0) {
        let key = r.split(|b| *b == b'\n').next().unwrap_or_default();
        let Some(rest) = key.strip_prefix(b"filter.") else { continue };
        let Some(dot) = rest.iter().rposition(|b| *b == b'.') else {
            continue;
        };
        let n = std::str::from_utf8(&rest[..dot]).map_err(|_| NoFilters::NotUtf8)?;
        if n.contains('=') {
            return Err(NoFilters::Planted);
        }
        names.push(n);
    }
    names.sort_unstable();
    names.dedup();
    Ok(names
        .iter()
        .flat_map(|n| ["clean=", "smudge=", "process=", "required=false"].map(|k| ["-c".to_string(), format!("filter.{n}.{k}")]))
        .flatten()
        .collect())
}

/// tmux-review's BIGCAP: past this a file is never hashed, only reported.
const BIGCAP: u64 = 32 * 1024 * 1024;

static IDX_SEQ: AtomicUsize = AtomicUsize::new(0);
static SWEEP: Once = Once::new();

/// Every scratch dir's name starts so, a leaked one too: the sweep reads it.
const SCRATCH: &str = "cockpit-tui-idx.";
/// The excludes file's name before it moved into a scratch dir (#433).
const OLD_PS: &str = "cockpit-tui-ps.";

/// One scan's private dir for its index copy and pathspec file (#435). A
/// shared temp dir is the agent's to write too: a fixed name there was a
/// symlink the copy wrote through. This one is mkdir'd 0700 under a name no
/// one can guess, never reused. Drop removes it on a return and on an unwind.
/// An exit skips Drop, so while the dir lives it also holds a slot of
/// [`STATE`], and [`drop_in_flight`] removes it on each exit that runs code
/// (#2387). What a SIGKILL, a SIGINT, a full table, or a SIGHUP or SIGTERM
/// outside the board (only the board sets their handler, so `--json`,
/// `--rows`, `info` and `diffstat` keep the default action) leaves,
/// [`sweep_stale`] takes.
struct Scratch {
    dir: PathBuf,
    /// Its slot in [`STATE`], or None when [`register`] gave none.
    slot: Option<usize>,
}

impl Scratch {
    /// The order makes an exit's sweep miss no dir (#2387): the path goes into
    /// a slot, the dir is made, the slot turns LIVE (SeqCst, which is a
    /// release), then CLOSING is read (SeqCst). [`drop_in_flight`] stores
    /// CLOSING (SeqCst), then takes each LIVE slot with a SeqCst
    /// compare-exchange. If that reads LIVE, it synchronizes-with the LIVE
    /// store, so the mkdir happens-before the sweep's rmdir. If it read FREE or
    /// WRITING, that read comes before the LIVE store in the one total order of
    /// SeqCst operations: CLOSING's store, that read, LIVE, then the load here,
    /// which reads true, and the new dir goes at once. A signal that ends the
    /// process between the mkdir and the LIVE store leaves the dir to
    /// [`sweep_stale`]: a few instructions on a thread that never runs again.
    fn new() -> Option<Scratch> {
        // git resolves GIT_INDEX_FILE and --pathspec-from-file against `-C root`
        let tmp = std::path::absolute(std::env::temp_dir()).ok()?;
        SWEEP.call_once(|| sweep_stale(&tmp));
        let pid = std::process::id();
        let key = RandomState::new().hash_one((pid, IDX_SEQ.fetch_add(1, Ordering::Relaxed)));
        let dir = tmp.join(format!("{SCRATCH}{pid}.{key:016x}"));
        let slot = match register(std::os::unix::ffi::OsStrExt::as_bytes(dir.as_os_str())) {
            Ok(i) => Some(i),
            Err(why) => {
                // the scan still runs: only the exit's clean-up of this dir is lost
                super::log(&format!(
                    "gitsafe: no exit slot ({why}): {} stays on an exit until the hour's sweep",
                    dir.display()
                ));
                None
            }
        };
        if DirBuilder::new().mode(0o700).create(&dir).is_err() {
            // EEXIST on anything there
            if let Some(i) = slot {
                release(i);
            }
            return None;
        }
        let s = Scratch { dir, slot };
        if let Some(i) = s.slot {
            STATE[i].store(LIVE, Ordering::SeqCst);
        }
        // no scan starts once the process is leaving: Drop takes the dir back
        if CLOSING.load(Ordering::SeqCst) {
            return None;
        }
        Some(s)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // the dir first: a slot freed before it would leave a dir no slot names
        let _ = std::fs::remove_dir_all(&self.dir);
        if let Some(i) = self.slot {
            release(i);
        }
    }
}

/// How many scans can hold a slot at once (#2387): one per folder in flight
/// across reads, 8 at a time per read. Past it a scan runs with no slot, and
/// tui.log says so.
const SLOTS: usize = 64;
/// One slot's bytes: an absolute path and its NUL. PATH_MAX holds any path the
/// kernel opens.
const PATH_LEN: usize = libc::PATH_MAX as usize;
/// What git may leave in a scratch dir, unlinked before its rmdir. No
/// sharedindex.* lands here: git writes the copy whole ([`command`]), and a copy
/// it never writes, of a split index, reads its shared index from the repo's git
/// dir (git 2.53.0, #2388).
const LEFT: [&[u8]; 3] = [b"index.lock", b"index", b"pathspec"];
/// The longest name in [`LEFT`].
const LONGEST: usize = 10;
const _: () = assert!(LEFT[0].len() == LONGEST && LEFT[1].len() <= LONGEST && LEFT[2].len() <= LONGEST);
// the signal path takes only lock-free atomics
const _: () = assert!(cfg!(target_has_atomic = "8"));

/// No dir.
const FREE: u8 = 0;
/// A scratch is writing its path in; the sweep skips it.
const WRITING: u8 = 1;
/// The path is whole, and its dir may exist.
const LIVE: u8 = 2;
/// The exit's sweep holds it; it is never written again.
const TAKEN: u8 = 3;

static STATE: [AtomicU8; SLOTS] = [const { AtomicU8::new(FREE) }; SLOTS];
static PATHS: [Slot; SLOTS] = [const { Slot(UnsafeCell::new([0; PATH_LEN])) }; SLOTS];
/// Set by the first [`drop_in_flight`]: from then on no scratch dir is kept.
static CLOSING: AtomicBool = AtomicBool::new(false);

/// One slot's path. Written only by the thread that moved its [`STATE`] from
/// FREE to WRITING; read only once it is LIVE or TAKEN.
struct Slot(UnsafeCell<[u8; PATH_LEN]>);

// SAFETY: the bytes are written only under WRITING, which one thread holds, and
// read only under LIVE or TAKEN, after an acquire of the store that set them.
unsafe impl Sync for Slot {}

/// Why [`register`] gave no slot.
#[derive(Debug, PartialEq)]
enum NoSlot {
    Full,
    TooLong,
}

impl std::fmt::Display for NoSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NoSlot::Full => write!(f, "full: {SLOTS} scans in flight"),
            NoSlot::TooLong => write!(f, "path too long"),
        }
    }
}

/// A slot holding `dir`, left WRITING: [`Scratch::new`] turns it LIVE once
/// the dir is made.
fn register(dir: &[u8]) -> Result<usize, NoSlot> {
    // the dir, a slash, the longest name and a NUL
    if dir.len() + 1 + LONGEST + 1 > PATH_LEN {
        return Err(NoSlot::TooLong);
    }
    for (i, s) in STATE.iter().enumerate() {
        if s.compare_exchange(FREE, WRITING, Ordering::Acquire, Ordering::Relaxed).is_ok() {
            // SAFETY: WRITING is this thread's alone, and no reader reads it
            let p = unsafe { &mut *PATHS[i].0.get() };
            p[..dir.len()].copy_from_slice(dir);
            p[dir.len()] = 0;
            return Ok(i);
        }
    }
    Err(NoSlot::Full)
}

/// Frees slot `i`, unless the exit's sweep took it: a TAKEN slot stays so.
fn release(i: usize) {
    let _ = STATE[i].fetch_update(Ordering::Release, Ordering::Relaxed, |s| (s != TAKEN).then_some(FREE));
}

/// Who calls [`drop_in_flight`]: a signal handler may make only
/// async-signal-safe calls.
pub enum Caller {
    Signal,
    Thread,
}

/// The one exit sweep (#2387): every exit that skips Drop and runs code calls
/// it, the board's `q` and the one-shot reads at main's end, the board's SIGHUP
/// and SIGTERM handler, the hangup watch, `out`'s exits and the panic hook. It
/// removes the dir of every scan still in flight, and no scratch dir is kept
/// after it. The scan threads run on meanwhile; their git finds its dir gone
/// and that count is lost. Never call it from a forked child's pre_exec: the
/// child's copy of the table names the parent's live dirs.
///
/// On the signal path every call is async-signal-safe (signal-safety(7)):
/// lock-free atomics, byte copies into a stack buffer, unlink, rmdir, errno and
/// write. Nothing allocates or locks. A dir it cannot remove is said: on
/// stderr in one fixed line from a handler, in tui.log by path otherwise.
pub fn drop_in_flight(from: Caller) {
    CLOSING.store(true, Ordering::SeqCst);
    let mut left = false;
    for (state, slot) in STATE.iter().zip(&PATHS) {
        // a TAKEN slot may be another sweep's that the process ends before it is done
        match state.compare_exchange(LIVE, TAKEN, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) | Err(TAKEN) => {}
            Err(_) => continue,
        }
        // SAFETY: a LIVE or TAKEN slot's bytes are never written again
        let p = unsafe { &*slot.0.get() };
        let n = p.iter().position(|b| *b == 0).unwrap_or(0);
        let mut buf = [0u8; PATH_LEN];
        for name in LEFT {
            buf[..n].copy_from_slice(&p[..n]);
            buf[n] = b'/';
            buf[n + 1..n + 1 + name.len()].copy_from_slice(name);
            buf[n + 1 + name.len()] = 0;
            // SAFETY: buf is NUL-ended inside its length (register checked the room)
            unsafe { libc::unlink(buf.as_ptr().cast()) };
        }
        // SAFETY: the slot's path is NUL-ended; errno is this thread's own
        let gone = unsafe { libc::rmdir(p.as_ptr().cast()) == 0 || *libc::__errno_location() == libc::ENOENT };
        if !gone {
            left = true;
            if let Caller::Thread = from {
                super::log(&format!("gitsafe: an exit could not remove {}", String::from_utf8_lossy(&p[..n])));
            }
        }
    }
    if left && matches!(from, Caller::Signal) {
        const SAID: &[u8] = b"cockpit-tui: an exit left a git scan's scratch folder in TMPDIR; the hour's sweep takes it\n";
        // SAFETY: write takes a buffer it only reads
        unsafe { libc::write(libc::STDERR_FILENO, SAID.as_ptr().cast(), SAID.len()) };
    }
}

/// `src` copied to a new file `dst`, with `src`'s mtime. Public for a test
/// that plants a symlink at `dst`.
#[doc(hidden)]
pub fn copy_index(src: &Path, dst: &Path) -> std::io::Result<()> {
    let mut from = File::open(src)?;
    let mtime = from.metadata()?.modified()?;
    let mut to = File::options().write(true).create_new(true).mode(0o600).open(dst)?;
    std::io::copy(&mut from, &mut to)?;
    to.set_modified(mtime)
}

/// Past this a scratch entry is a killed scan's: a scan takes well under a second.
const STALE: std::time::Duration = std::time::Duration::from_secs(3600);

/// Removes what a killed scan left in `tmp`: a scratch dir, or a bare index
/// copy or excludes file from before them, last changed over [`STALE`] ago.
/// Age alone says stale: a pid is never read, since a live board may run
/// under another name or in another pid namespace. Only those exact names,
/// only the user's own, and a symlink is never followed or removed.
pub fn sweep_stale(tmp: &Path) {
    let Ok(entries) = std::fs::read_dir(tmp) else { return };
    let uid = crate::store::euid();
    let now = std::time::SystemTime::now();
    for e in entries.flatten() {
        if !e.file_name().to_str().is_some_and(scratch_name) {
            continue;
        }
        let p = e.path();
        let Ok(m) = std::fs::symlink_metadata(&p) else { continue };
        let old = m.modified().is_ok_and(|t| now.duration_since(t).is_ok_and(|age| age > STALE));
        if m.uid() != uid || !old {
            continue;
        }
        let gone = if m.is_dir() {
            std::fs::remove_dir_all(&p)
        } else if m.is_file() {
            std::fs::remove_file(&p)
        } else {
            continue;
        };
        if gone.is_ok() {
            crate::out::err_line(format_args!(
                "cockpit-tui: level=info msg=\"swept a stale scratch entry\" path={p:?}"
            ));
        }
    }
}

/// `cockpit-tui-idx.<digits>.<hex>` or `cockpit-tui-ps.<digits>.<hex>`, exactly.
fn scratch_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix(SCRATCH).or_else(|| name.strip_prefix(OLD_PS)) else {
        return false;
    };
    let all = |s: &str, f: fn(&u8) -> bool| !s.is_empty() && s.bytes().all(|b| f(&b));
    rest.split_once('.')
        .is_some_and(|(pid, tail)| all(pid, u8::is_ascii_digit) && all(tail, u8::is_ascii_hexdigit))
}

/// Lines added, deleted, files new against HEAD, and the board's `±` string.
pub type Stat = (u64, u64, u64, String);

/// Why [`tree_stat`] gave no count.
#[derive(Debug, PartialEq)]
pub enum NoStat {
    /// git failed: not a repo, a HEAD git could not read, a diff that failed.
    Failed,
    /// its git ran past [`SCAN_WAIT`] and was killed (#2367).
    TimedOut,
    /// the wait for its git failed, in these words (#2459).
    WaitFailed(String),
}

impl From<NotRun> for NoStat {
    fn from(e: NotRun) -> NoStat {
        match e {
            NotRun::Late => NoStat::TimedOut,
            NotRun::WaitFailed(why) => NoStat::WaitFailed(why),
        }
    }
}

/// tmux-review's `tree_diff`, so `prefix r` and the board agree: both keep an untracked nested
/// repo out of their add ([`nested_repo`], #2585), which the board counts once in `?N new` and the
/// review cannot diff. The index copy
/// keeps its mtime, or git's racy check trusts a same-second edit as clean.
/// The count is against HEAD, all of its git within [`SCAN_WAIT`].
pub fn tree_stat(root: &str, gitdir: &str) -> Result<Stat, NoStat> {
    tree_stat_with(root, gitdir, SCAN_WAIT, &write_new)
}

/// A file at `p` holding `bytes`, never one that was already there.
fn write_new(p: &Path, bytes: &[u8]) -> std::io::Result<()> {
    File::options().write(true).create_new(true).mode(0o600).open(p)?.write_all(bytes)
}

/// The count's list of what changed (#2585): the repo's filter drivers, blanked, and the one
/// `git status` record per path, all of its git before `end`. [`tree_stat_with`] counts from it,
/// and `cockpit-tui nested-repos` reads its nested repos ([`nested_repo`]).
fn listed(root: &str, end: Instant) -> Result<(Vec<String>, Vec<u8>), NoStat> {
    let (code, cfg) = run_by(root, &[], None, &FILTER_CONFIG, end)?;
    let filters = filters_read(code, &cfg).map_err(|_| NoStat::Failed)?;
    // One pass lists every path the count can see change: `1` (changed) and `u`
    // (unmerged) records, and `?` for each untracked file. --no-renames keeps one
    // record per path, and the diff's -M below pairs a rename's two ends. A
    // submodule's own dirt is not read (#428), a moved commit still is. Hashing a
    // touched file runs its clean filter, so the blanking flags go first.
    // status.showStash would add a `# stash N` record, which the parse below
    // refuses, so it is off. -c, not --no-show-stash, works on every git. Checked
    // with git 2.53.0 under these flags: status.branch, status.aheadBehind,
    // status.renames, status.showUntrackedFiles, status.relativePaths,
    // status.submoduleSummary, status.short, status.compact,
    // status.displayCommentPrefix, status.showIgnored, color.status,
    // core.quotePath, core.untrackedCache, diff.renames, diff.ignoreSubmodules and
    // submodule.<name>.ignore leave this output as it is.
    let args = [
        "-c",
        "status.showStash=false",
        "status",
        "--porcelain=v2",
        "-z",
        "--untracked-files=all",
        "--ignore-submodules=dirty",
        "--no-renames",
    ];
    let (code, listing) = run_by(root, &filters, None, &args, end)?;
    if code != Some(0) {
        return Err(NoStat::Failed);
    }
    Ok((filters, listing))
}

/// #2402, #2585: whether a `?` path of [`listed`] is an untracked nested repo. With
/// --untracked-files=all, status shows "individual files in untracked directories"
/// (git-status(1)), so a path ending in "/" is a folder git would not go into: a nested repo,
/// which dir.c's treat_directory (git v2.53.0) lists as one untracked entry. The board's count
/// and tmux-review's add (`cockpit-tui nested-repos`, scripts/lib/review-diff.sh) both keep it
/// out of `git add -N`, which would record it as a gitlink: the diff counts that as a line, and
/// with no commit in it cannot hash it at all.
pub(crate) fn nested_repo(p: &[u8]) -> bool {
    p.ends_with(b"/")
}

/// [`tree_stat`] with every git it runs within `wait` of its start, one deadline for them all
/// (#2367), and the untracked paths' pathspec file written by `write_pathspec`: a test makes
/// that one write fail, or panic, and nothing else.
#[doc(hidden)]
pub fn tree_stat_with(
    root: &str,
    gitdir: &str,
    wait: Duration,
    write_pathspec: &dyn Fn(&Path, &[u8]) -> std::io::Result<()>,
) -> Result<Stat, NoStat> {
    let end = Instant::now() + wait;
    let (filters, listing) = listed(root, end)?;
    if listing.is_empty() {
        return Ok((0, 0, 0, "clean".into()));
    }
    let (mut tracked, mut touched, mut dropped, mut fresh, mut nested) = (vec![], vec![], vec![], vec![], vec![]);
    for rec in listing.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let (xy, path) = match rec[0] {
            b'1' => xy_path(rec, 8).ok_or(NoStat::Failed)?,
            b'u' => xy_path(rec, 10).ok_or(NoStat::Failed)?,
            b'?' => {
                let p = rec.strip_prefix(b"? ").ok_or(NoStat::Failed)?;
                // a nested repo counts once in `?N new`, as any untracked path (#454), and goes
                // to neither the add nor the diff
                if nested_repo(p) {
                    nested.push(p);
                } else {
                    fresh.push(p);
                }
                continue;
            }
            _ => return Err(NoStat::Failed), // a record this parse does not know: no guess
        };
        if xy[0] == b'D' {
            dropped.push(path);
        }
        if xy[1] != b'.' {
            touched.push(path);
        }
        tracked.push(path);
    }
    // #454, the owner's pick: `+a -d` counts tracked changes only. A file the real
    // index does not hold is untracked: the intent-to-add below only lets the diff
    // see it, and it counts once, in `?N new`, its lines nowhere. A staged new
    // file is tracked and counts.
    let untracked: std::collections::HashSet<&[u8]> = fresh.iter().chain(&nested).copied().collect();
    let big: std::collections::HashSet<&[u8]> = touched
        .iter()
        .chain(&fresh)
        .copied()
        .filter(|p| std::fs::metadata(Path::new(root).join(OsStr::from_bytes(p))).is_ok_and(|m| m.is_file() && m.len() > BIGCAP))
        .collect();
    // a HEAD git failed to read is no unborn tree: no count, as a failed diff (#2277)
    let unborn = match head(|a| run_by(root, &[], None, a, end))? {
        Head::Commit(_) => false,
        Head::Unborn => true,
        Head::Failed => return Err(NoStat::Failed),
    };
    let scratch = Scratch::new().ok_or(NoStat::Failed)?;
    let idx = scratch.dir.join("index");
    if copy_index(&Path::new(gitdir).join("index"), &idx).is_err() {
        let _ = std::fs::remove_file(&idx); // no index yet: git starts an empty one
    }
    // Only the untracked paths go to add, read from a file: a path need not be
    // UTF-8, and thousands of them would pass ARG_MAX. A gitlink is tracked, so
    // add never runs a status inside one (#428).
    if !fresh.is_empty() {
        let mut list = vec![];
        for p in &fresh {
            list.extend_from_slice(spec(":(literal)", p).as_bytes());
            list.push(0);
        }
        let ps = scratch.dir.join("pathspec");
        if write_pathspec(&ps, &list).is_err() {
            return Err(NoStat::Failed); // never an add without its list
        }
        let mut from = OsString::from("--pathspec-from-file=");
        from.push(&ps);
        // --sparse (git 2.34): in a sparse checkout an untracked file outside the
        // cone is added as one inside it is; without it add exits 1 and the count
        // is lost (RelNotes 2.34.0; git-add(1), --sparse)
        let (code, _) = run_by(
            root,
            &filters,
            Some(&idx),
            &[
                OsString::from("add"),
                "-N".into(),
                "--sparse".into(),
                from,
                "--pathspec-file-nul".into(),
            ],
            end,
        )?;
        // a path gone since status stops the whole add (git exits 128): no count
        // from a copy that holds none of them
        if code != Some(0) {
            return Err(NoStat::Failed);
        }
    }
    let specs: Vec<OsString> = tracked
        .iter()
        .chain(&fresh)
        .filter(|p| !big.contains(*p))
        .map(|p| spec(":(literal)", p))
        .collect();
    // One diff call, so -M pairs a rename's two ends: rename detection never spans
    // two calls, and git diff takes no pathspec file. The list goes on it while it
    // fits ARGS_BUDGET (#665's ARG_MAX). Past that, the diff takes no list and
    // excludes only `big`. That is a size bound, not a second source: a path
    // status did not list is the same in HEAD, the index and the tree, so it adds
    // no row and pairs with nothing, and the count is the same.
    let some = !specs.is_empty();
    let limit = if specs.iter().map(|s| arg_cost(s)).sum::<usize>() <= ARGS_BUDGET {
        specs
    } else {
        big.iter().map(|p| spec(":(exclude,literal)", p)).collect()
    };
    // -z: paths raw, as status gives them, so a name with a tab, a quote or a
    // non-UTF-8 byte compares as itself (#657 review)
    let diff = |rev: &[&str]| -> Result<Vec<u8>, NoStat> {
        let mut args: Vec<OsString> = [
            "-c",
            "core.quotePath=false",
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            // a gitlink's commit still counts (`1 1 sub`, as prefix r has it);
            // its dirt, which takes a status inside it, does not
            "--ignore-submodules=dirty",
            // renames on whatever diff.renames says: a staged `git mv` is a rename
            "-M",
            "--numstat",
            "-z",
        ]
        .map(OsString::from)
        .into();
        args.extend(rev.iter().map(OsString::from));
        args.push("--".into());
        args.extend(limit.iter().cloned());
        match run_by(root, &filters, Some(&idx), &args, end)? {
            (Some(0), out) => Ok(out),
            _ => Err(NoStat::Failed),
        }
    };
    // An unborn tree has no commit to diff: the staged lines (the index against
    // nothing) and the worktree's change to them, both, every time (#657 review).
    // With every listed path past BIGCAP there is nothing left to diff.
    let outs: Vec<Vec<u8>> = match (some, unborn) {
        (false, _) => vec![],
        (true, true) => vec![diff(&[])?, diff(&["--cached"])?],
        (true, false) => vec![diff(&["HEAD"])?],
    };
    let num = |x: &[u8]| std::str::from_utf8(x).ok().and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
    let (mut add, mut del, mut rows) = (0u64, 0u64, false);
    // a tracked file whose lines left the tree for an untracked one: a plain `mv`
    // (rename detection pairs it with the new name's intent-to-add copy), or
    // `git rm --cached`, deleted from the real index and in the tree still,
    // untracked (the copy re-adds it unchanged, so no row shows at all)
    let mut gone: Vec<&[u8]> = dropped.into_iter().filter(|p| untracked.contains(p)).collect();
    for out in &outs {
        let mut t = out.split(|b| *b == 0);
        while let Some(rec) = t.next() {
            let mut f = rec.splitn(3, |b| *b == b'\t');
            let (Some(a), Some(d), Some(path)) = (f.next(), f.next(), f.next()) else {
                continue;
            };
            rows = true;
            if path.is_empty() {
                // a rename: its source and destination follow, NUL-ended
                let (Some(src), Some(dst)) = (t.next(), t.next()) else { break };
                if untracked.contains(dst) {
                    gone.push(src);
                    continue;
                }
            } else if untracked.contains(path) {
                continue;
            }
            add += num(a);
            del += num(d);
        }
    }
    del += base_lines(root, &filters, unborn, &gone, end)?;
    drop(scratch);
    let new = untracked.len() as u64;
    if !rows && new == 0 && del == 0 && big.is_empty() {
        return Ok((0, 0, 0, "clean".into()));
    }
    let mut pm = format!("+{add} -{del}");
    if new > 0 {
        pm.push_str(&format!("  ?{new} new"));
    }
    Ok((add, del, new, pm))
}

/// The XY field and the path of a `git status --porcelain=v2 -z` record with `n`
/// space-separated fields before its path, which may hold spaces itself.
fn xy_path(rec: &[u8], n: usize) -> Option<(&[u8], &[u8])> {
    let f: Vec<&[u8]> = rec.splitn(n + 1, |b| *b == b' ').collect();
    match f[..] {
        [_, xy, .., path] if f.len() == n + 1 && xy.len() == 2 => Some((xy, path)),
        _ => None,
    }
}

/// `p`, a path byte for byte, as a pathspec under `magic`.
fn spec(magic: &str, p: &[u8]) -> OsString {
    let mut s = OsString::from(magic);
    s.push(OsStr::from_bytes(p));
    s
}

/// The lines `paths` held at HEAD, the diff's base: the empty tree diffed
/// against it, so each path's lines are its additions. 0 in an unborn tree or
/// with no paths, which is the usual case: these are only the files a plain `mv`
/// or `git rm --cached` took out of the tracked tree. Its git runs by `end`, the count's.
fn base_lines(root: &str, filters: &[String], unborn: bool, paths: &[&[u8]], end: Instant) -> Result<u64, NoStat> {
    if unborn || paths.is_empty() {
        return Ok(0);
    }
    let (code, empty) = run_by(root, &[], None, &["hash-object", "-t", "tree", "/dev/null"], end)?;
    let empty = String::from_utf8_lossy(&empty);
    let empty = empty.trim();
    if code != Some(0) || empty.is_empty() {
        return Err(NoStat::Failed);
    }
    let mut args: Vec<OsString> = [
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "--numstat",
        "-z",
    ]
    .map(OsString::from)
    .into();
    args.extend([OsString::from(empty), OsString::from("HEAD"), OsString::from("--")]);
    // one pathspec matches a path once: sorted and deduped, no path sits in two batches
    let mut paths = paths.to_vec();
    paths.sort_unstable();
    paths.dedup();
    let specs: Vec<OsString> = paths.iter().map(|p| spec(":(literal)", p)).collect();
    let num = |x: &[u8]| std::str::from_utf8(x).ok().and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
    let mut lines = 0;
    for batch in batches(&specs, ARGS_BUDGET) {
        let (code, out) = run_by(root, filters, None, &[&args[..], batch].concat(), end)?;
        if code != Some(0) {
            return Err(NoStat::Failed);
        }
        lines += out
            .split(|b| *b == 0)
            .filter_map(|r| r.split(|b| *b == b'\t').next())
            .map(num)
            .sum::<u64>();
    }
    Ok(lines)
}

/// Pathspec bytes on one diff, [`tree_stat_with`]'s or one of [`base_lines`]'s
/// (#665). A plain `mv` of a big tree drops thousands of paths, and all of them
/// on one command line passed ARG_MAX: the spawn failed and the row read `?`. Linux allows at least 128 KiB of
/// arguments and environment together; half of that leaves the rest to the
/// environment and the fixed flags. A test lowers it to cross it cheaply.
#[cfg(not(test))]
const ARGS_BUDGET: usize = 64 * 1024;
#[cfg(test)]
const ARGS_BUDGET: usize = 256;

/// What execve counts for one argument: its bytes, a NUL and a pointer.
fn arg_cost(s: &OsStr) -> usize {
    s.len() + 1 + std::mem::size_of::<usize>()
}

/// `specs` cut in order into runs costing at most `budget` bytes each, as
/// [`arg_cost`] counts them. A spec over the budget goes alone, so every spec is
/// in exactly one run.
fn batches(specs: &[OsString], budget: usize) -> Vec<&[OsString]> {
    let mut out = vec![];
    let (mut start, mut used) = (0, 0);
    for (i, s) in specs.iter().enumerate() {
        let cost = arg_cost(s);
        if i > start && used + cost > budget {
            out.push(&specs[start..i]);
            (start, used) = (i, 0);
        }
        used += cost;
    }
    if start < specs.len() {
        out.push(&specs[start..]);
    }
    out
}

/// `cockpit-tui git-flags [--filters <dir>]`: one word per line, so a shell
/// caller can `mapfile` it straight into an argv.
pub fn git_flags(args: &[String]) -> i32 {
    let words: Vec<String> = match args {
        [] => SAFE.iter().map(|s| s.to_string()).collect(),
        [f, dir] if f == "--filters" => match no_filters(dir) {
            Ok(w) => w,
            Err(NoFilters::Planted) => {
                crate::out::err_line("cockpit-tui: refusing: filter driver name contains '='");
                return 1;
            }
            Err(NoFilters::NotUtf8) => {
                crate::out::err_line("cockpit-tui: refusing: filter driver name is not valid UTF-8");
                return 1;
            }
            Err(NoFilters::Unread(code)) => {
                crate::out::err_line(format_args!("cockpit-tui: refusing: {}", unread(code)));
                return 1;
            }
            Err(NoFilters::NotRun(why)) => {
                crate::out::err_line(format_args!("cockpit-tui: refusing: {why}"));
                return 1;
            }
        },
        _ => {
            crate::out::err_line("usage: cockpit-tui git-flags [--filters <dir>]");
            return 2;
        }
    };
    for w in words {
        crate::out::line(w);
    }
    0
}

/// `cockpit-tui diffstat <root>`: `<add>\t<del>\t<new>\t<pm>`, against HEAD.
/// The git dir comes off `<root>/.git` itself (a dir, or a `gitdir:` file): no fork.
/// Exit 1 when git fails, with one line on stderr when the wait for it failed (#2459), and 3
/// with one line on stderr when its git ran past [`SCAN_WAIT`].
pub fn diffstat(args: &[String]) -> i32 {
    let root = match args {
        [r] => r,
        _ => {
            crate::out::err_line("usage: cockpit-tui diffstat <root>");
            return 2;
        }
    };
    let dotgit = Path::new(root).join(".git");
    let gitdir = if dotgit.is_dir() {
        dotgit
    } else {
        let Some(gd) = std::fs::read_to_string(&dotgit)
            .ok()
            .and_then(|s| s.lines().next()?.strip_prefix("gitdir: ").map(str::to_string))
        else {
            return 1;
        };
        Path::new(root).join(gd) // an absolute gitdir replaces root
    };
    match tree_stat(root, &gitdir.to_string_lossy()) {
        Ok((a, d, n, pm)) => {
            crate::out::line(format_args!("{a}\t{d}\t{n}\t{pm}"));
            0
        }
        Err(NoStat::Failed) => 1,
        Err(NoStat::WaitFailed(why)) => {
            crate::out::err_line(format_args!("cockpit-tui: diffstat: {why}"));
            1
        }
        Err(NoStat::TimedOut) => {
            crate::out::err_line(format_args!("cockpit-tui: diffstat: {}", timed_out(SCAN_WAIT)));
            3
        }
    }
}

/// `cockpit-tui nested-repos <dir>` (#2585): one `:(top,exclude,literal)<path>` record per
/// untracked nested repo in `<dir>`'s repo ([`nested_repo`]), the path from the root without its
/// "/", each ended by a NUL: the excludes tmux-review's add takes (scripts/lib/review-diff.sh's
/// `scratch_index`). Nothing for a repo with none. Exit 1 when git fails, with one line on stderr
/// when the wait for it failed, and 3 with one line on stderr when its git ran past
/// [`SCAN_WAIT`].
pub fn nested_repos(args: &[String]) -> i32 {
    let dir = match args {
        [d] => d,
        _ => {
            crate::out::err_line("usage: cockpit-tui nested-repos <dir>");
            return 2;
        }
    };
    let listing = match listed(dir, Instant::now() + SCAN_WAIT) {
        Ok((_, l)) => l,
        Err(NoStat::Failed) => return 1,
        Err(NoStat::WaitFailed(why)) => {
            crate::out::err_line(format_args!("cockpit-tui: nested-repos: {why}"));
            return 1;
        }
        Err(NoStat::TimedOut) => {
            crate::out::err_line(format_args!("cockpit-tui: nested-repos: {}", timed_out(SCAN_WAIT)));
            return 3;
        }
    };
    let mut out = vec![];
    for p in listing
        .split(|b| *b == 0)
        .filter_map(|r| r.strip_prefix(b"? "))
        .filter(|p| nested_repo(p))
    {
        out.extend_from_slice(b":(top,exclude,literal)");
        out.extend_from_slice(&p[..p.len() - 1]);
        out.push(0);
    }
    crate::out::bytes(&out);
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    // the tests' write of a fake to exec (#2698)
    mod exec {
        include!("../../tests/fake/exec.rs");
    }

    /// #2387: a scratch dir holds a slot, LIVE and naming it, until it drops.
    #[test]
    fn a_scratch_holds_a_slot_until_it_drops() {
        let s = Scratch::new().expect("a scratch dir");
        let i = s.slot.expect("a slot");
        let dir = s.dir.clone();
        assert_eq!(STATE[i].load(Ordering::SeqCst), LIVE);
        // SAFETY: a LIVE slot's bytes are not written
        let held = unsafe { &*PATHS[i].0.get() };
        let n = held.iter().position(|b| *b == 0).unwrap();
        assert_eq!(&held[..n], dir.as_os_str().as_encoded_bytes());
        drop(s);
        assert!(!dir.exists(), "{dir:?}");
    }

    /// #2387: a path with no room for its longest child name takes no slot.
    #[test]
    fn a_path_with_no_room_for_index_lock_takes_no_slot() {
        let fits = vec![b'/'; PATH_LEN - LONGEST - 2];
        let i = register(&fits).expect("the longest path that fits");
        release(i);
        assert_eq!(register(&vec![b'/'; PATH_LEN - LONGEST - 1]), Err(NoSlot::TooLong));
    }

    /// The child half of the exit-sweep rows: the sweep sets CLOSING for the process's
    /// life, so each runs in a process of its own. With `GITSAFE_CHILD` unset it returns.
    #[test]
    fn child() {
        let Ok(how) = std::env::var("GITSAFE_CHILD") else { return };
        match how.as_str() {
            // a dir holding all that git may leave goes whole
            "sweep" => {
                let s = Scratch::new().unwrap();
                for f in ["index", "pathspec", "index.lock"] {
                    std::fs::write(s.dir.join(f), "x").unwrap();
                }
                drop_in_flight(Caller::Thread);
                std::mem::forget(s);
            }
            // the slot is free again once the dir drops
            "release" => {
                let s = Scratch::new().unwrap();
                let i = s.slot.unwrap();
                drop(s);
                assert_eq!(STATE[i].load(Ordering::SeqCst), FREE);
            }
            // a slot another sweep took and did not finish is cleaned too
            "taken" => {
                let s = Scratch::new().unwrap();
                STATE[s.slot.unwrap()].store(TAKEN, Ordering::SeqCst);
                drop_in_flight(Caller::Thread);
                std::mem::forget(s);
            }
            // #2367: a count whose status and diff each take 0.6 of its wait runs past it, as
            // one deadline covers all of its git
            "scan" => {
                let root = std::env::var("GITSAFE_REPO").unwrap();
                let t = Instant::now();
                let got = tree_stat_with(&root, &format!("{root}/.git"), Duration::from_secs(2), &write_new);
                let took = t.elapsed();
                assert_eq!(got, Err(NoStat::TimedOut), "after {took:?}");
                assert!(took < Duration::from_millis(2800), "it ended after {took:?}");
            }
            // #2367: a count whose one slow git outlives its 1 s wait times out, not fails. One
            // mode per row, so each row's run_slow has a folder of its own.
            "scanhead" | "scancfg" | "scanadd" | "scanhash" | "scanbase" => {
                let root = std::env::var("GITSAFE_REPO").unwrap();
                let got = tree_stat_with(&root, &format!("{root}/.git"), Duration::from_secs(1), &write_new);
                assert_eq!(got, Err(NoStat::TimedOut));
            }
            // #2367: a rev-parse that does not answer in PROBE_WAIT, 2 s, is a timeout
            "probe" => {
                let root = std::env::var("GITSAFE_REPO").unwrap();
                let t = Instant::now();
                let got = super::super::fleet::probe(&root);
                let took = t.elapsed();
                assert!(
                    matches!(got, super::super::fleet::Located::TimedOut),
                    "not a timeout after {took:?}"
                );
                assert!(
                    took >= Duration::from_secs(2) && took < Duration::from_millis(2900),
                    "it ended after {took:?}"
                );
            }
            // #2467: a reftable HEAD's branch read shares the probe's one deadline with its
            // rev-parse, so two gits of 1.2 s each run past it together, at 2 s
            "probereftable" => {
                let root = std::env::var("GITSAFE_REPO").unwrap();
                std::fs::write(format!("{root}/.git/HEAD"), "ref: refs/heads/.invalid\n").unwrap();
                let t = Instant::now();
                let got = super::super::fleet::probe(&root);
                let took = t.elapsed();
                assert!(
                    matches!(got, super::super::fleet::Located::TimedOut),
                    "not a timeout after {took:?}"
                );
                assert!(
                    took >= Duration::from_secs(2) && took < Duration::from_millis(2900),
                    "it ended after {took:?}"
                );
            }
            // #2367: a branch read whose git does not answer in PROBE_WAIT, 2 s, says it timed out
            "said" => {
                let root = std::env::var("GITSAFE_REPO").unwrap();
                let t = Instant::now();
                let got = git_said(&root, &BRANCH);
                let took = t.elapsed();
                assert_eq!(got, Err((None, "git timed out after 2 s".into())), "after {took:?}");
                assert!(took < Duration::from_millis(2900), "it ended after {took:?}");
            }
            "closing" => {
                drop_in_flight(Caller::Thread);
                assert!(Scratch::new().is_none(), "a scratch dir after the sweep");
            }
            "full" => {
                for _ in 0..SLOTS {
                    register(b"/nonexistent").unwrap();
                }
                std::mem::forget(Scratch::new().expect("a scan with no slot still runs"));
            }
            // a file no git leaves keeps the dir, and the sweep says so
            "left-thread" | "left-signal" => {
                let s = Scratch::new().unwrap();
                std::fs::write(s.dir.join("x"), "x").unwrap();
                drop_in_flight(if how == "left-thread" { Caller::Thread } else { Caller::Signal });
                std::mem::forget(s);
            }
            "panic" => {
                crate::panics::install();
                std::mem::forget(Scratch::new().unwrap());
                panic!("zz panic");
            }
            _ => panic!("no child mode {how:?}"),
        }
    }

    /// The test `child` run in mode `how` with a TMPDIR and a tui.log of its own: its exit,
    /// stderr, the `cockpit-tui-idx.*` names left in its TMPDIR and its tui.log.
    fn run_child(how: &str) -> (std::process::ExitStatus, String, Vec<String>, String) {
        use std::os::unix::process::CommandExt;
        let d = std::env::temp_dir().join(format!("cockpit-gitsafe-exit-{how}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let tmp = d.join("tmp");
        std::fs::create_dir_all(&tmp).unwrap();
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", "data::gitsafe::tests::child", "--test-threads=1", "--nocapture"])
            .env("GITSAFE_CHILD", how)
            .env("TMPDIR", &tmp)
            .env("COCKPIT_LOG", d.join("tui.log"))
            .stdin(Stdio::null());
        // SAFETY: setrlimit is async-signal-safe and reads one struct: no core file for the abort
        unsafe {
            c.pre_exec(|| {
                libc::setrlimit(libc::RLIMIT_CORE, &libc::rlimit { rlim_cur: 0, rlim_max: 0 });
                Ok(())
            })
        };
        let o = c.output().unwrap();
        let mut left: Vec<String> = std::fs::read_dir(&tmp)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(SCRATCH))
            .collect();
        left.sort();
        let log = std::fs::read_to_string(d.join("tui.log")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&d);
        (o.status, String::from_utf8_lossy(&o.stderr).into_owned(), left, log)
    }

    /// #2367: the test `child` in mode `how`, on a one-commit repo with a change, under a
    /// stand-in git first on PATH that sleeps `secs` before each call naming one of `words`,
    /// then runs the real git: its exit, and what it printed. With `rm_cached` the changed file
    /// also leaves the index (`git rm --cached`): untracked, so the count runs `add -N`, and
    /// gone from HEAD's tracked files, so it runs base_lines.
    fn run_slow(how: &str, words: &str, secs: &str, rm_cached: bool) -> (std::process::ExitStatus, String) {
        let d = std::env::temp_dir().join(format!("cockpit-gitsafe-slow-{how}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (repo, bin) = (d.join("repo"), d.join("bin"));
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        let git = |args: &[&str]| {
            let o = Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
                .args(args)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap();
            assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "first"]);
        std::fs::write(repo.join("a.txt"), "b\n").unwrap();
        if rm_cached {
            git(&["rm", "-q", "--cached", "a.txt"]);
        }
        let path = std::env::var_os("PATH").unwrap_or_default();
        let real = std::env::split_paths(&path).map(|p| p.join("git")).find(|g| g.is_file());
        let real = real.expect("a git on PATH");
        let shim = bin.join("git");
        let body = format!(
            "#!/bin/sh\nfor a; do for w in {words}; do [ \"$a\" = \"$w\" ] && sleep {secs}; done; done\nexec '{}' \"$@\"\n",
            real.display()
        );
        exec::write_exec(&shim, &body);
        let first = std::iter::once(bin).chain(std::env::split_paths(&path));
        let o = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "data::gitsafe::tests::child", "--test-threads=1"])
            .env("GITSAFE_CHILD", how)
            .env("GITSAFE_REPO", &repo)
            .env("PATH", std::env::join_paths(first).unwrap())
            .env("TMPDIR", &d)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&d);
        let said = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        (o.status, said)
    }

    /// #2367: one deadline covers every git a count runs: a status and a diff that each take
    /// 0.6 of the wait run past it together.
    #[test]
    fn a_count_whose_git_steps_together_outrun_its_wait_times_out() {
        let (st, said) = run_slow("scan", "status diff", "1.2", false);
        assert!(st.success(), "{st:?} {said}");
    }

    /// #2367: a count whose `rev-parse --verify HEAD` outlives its wait times out: the read
    /// of HEAD that gave no answer is no failed one.
    #[test]
    fn a_count_whose_head_read_outruns_its_wait_times_out() {
        let (st, said) = run_slow("scanhead", "rev-parse", "3", false);
        assert!(st.success(), "{st:?} {said}");
    }

    /// #2367: a count whose filter-config read outlives its wait times out, not fails.
    #[test]
    fn a_count_whose_config_read_outruns_its_wait_times_out() {
        let (st, said) = run_slow("scancfg", "config", "3", false);
        assert!(st.success(), "{st:?} {said}");
    }

    /// #2367: a count whose `add -N` of the untracked files outlives its wait times out.
    #[test]
    fn a_count_whose_intent_to_add_outruns_its_wait_times_out() {
        let (st, said) = run_slow("scanadd", "add", "3", true);
        assert!(st.success(), "{st:?} {said}");
    }

    /// #2367: a count whose base lines' `hash-object` of the empty tree outlives its wait
    /// times out.
    #[test]
    fn a_count_whose_empty_tree_read_outruns_its_wait_times_out() {
        let (st, said) = run_slow("scanhash", "hash-object", "3", true);
        assert!(st.success(), "{st:?} {said}");
    }

    /// #2367: a count whose base lines' diff from the empty tree outlives its wait times out.
    /// Only that diff names the empty tree, SHA-1's, as the test repo is.
    #[test]
    fn a_count_whose_base_lines_diff_outruns_its_wait_times_out() {
        let (st, said) = run_slow("scanbase", "4b825dc642cb6eb9a060e54bf8d69288fbee4904", "3", true);
        assert!(st.success(), "{st:?} {said}");
    }

    /// #2367: the fleet's rev-parse that does not answer in PROBE_WAIT is a timeout, at 2 s.
    #[test]
    fn a_rev_parse_past_the_probe_wait_is_a_timeout() {
        let (st, said) = run_slow("probe", "rev-parse", "5", false);
        assert!(st.success(), "{st:?} {said}");
    }

    /// #2467: a reftable HEAD's branch read and the rev-parse before it share PROBE_WAIT: each
    /// takes 1.2 s, and the probe is a timeout at 2 s, never a branch.
    #[test]
    fn a_reftable_head_read_past_the_shared_probe_wait_is_a_timeout() {
        let (st, said) = run_slow("probereftable", "rev-parse symbolic-ref", "1.2", false);
        assert!(st.success(), "{st:?} {said}");
    }

    /// #2367: `msg who`'s branch read (git_said) that does not answer in PROBE_WAIT says it
    /// timed out, in the words branch_of prints after "cannot read the branch of <dir>: ".
    #[test]
    fn a_branch_read_past_the_probe_wait_says_git_timed_out() {
        let (st, said) = run_slow("said", "symbolic-ref", "5", false);
        assert!(st.success(), "{st:?} {said}");
    }

    #[test]
    fn the_exit_sweep_unlinks_what_git_leaves_then_the_dir() {
        let (st, err, left, log) = run_child("sweep");
        assert!(st.success(), "{st:?} {err}");
        assert_eq!((left, log), (vec![], String::new()));
    }

    #[test]
    fn a_scratch_dir_frees_its_slot_when_it_drops() {
        let (st, err, left, _) = run_child("release");
        assert!(st.success(), "{st:?} {err}");
        assert_eq!(left, Vec::<String>::new());
    }

    #[test]
    fn the_exit_sweep_also_cleans_a_slot_another_sweep_took() {
        let (st, err, left, _) = run_child("taken");
        assert!(st.success(), "{st:?} {err}");
        assert_eq!(left, Vec::<String>::new());
    }

    #[test]
    fn no_scratch_dir_is_kept_once_the_exit_sweep_ran() {
        let (st, err, left, _) = run_child("closing");
        assert!(st.success(), "{st:?} {err}");
        assert_eq!(left, Vec::<String>::new());
    }

    #[test]
    fn a_full_table_says_so_in_tui_log_and_the_scan_still_runs() {
        let (st, err, left, log) = run_child("full");
        assert!(st.success(), "{st:?} {err}");
        assert_eq!(left.len(), 1, "{left:?}");
        assert!(log.contains("gitsafe: no exit slot (full: 64 scans in flight): "), "{log}");
        assert!(log.contains(&left[0]), "{log}");
    }

    #[test]
    fn a_dir_the_sweep_cannot_remove_is_said_in_tui_log_off_a_thread() {
        let (st, err, left, log) = run_child("left-thread");
        assert!(st.success(), "{st:?} {err}");
        assert_eq!(left.len(), 1, "{left:?}");
        assert!(
            log.contains("gitsafe: an exit could not remove ") && log.contains(&left[0]),
            "{log}"
        );
    }

    #[test]
    fn a_dir_the_sweep_cannot_remove_is_said_on_stderr_off_a_signal() {
        let (st, err, left, log) = run_child("left-signal");
        assert!(st.success(), "{st:?} {err}");
        assert_eq!((left.len(), log), (1, String::new()));
        assert!(
            err.contains("cockpit-tui: an exit left a git scan's scratch folder in TMPDIR; the hour's sweep takes it\n"),
            "{err}"
        );
    }

    /// The panic hook aborts, which runs no Drop: the sweep runs in the hook.
    #[test]
    fn a_panic_leaves_no_scratch_dir() {
        use std::os::unix::process::ExitStatusExt;
        let (st, err, left, _) = run_child("panic");
        assert_eq!(st.signal(), Some(libc::SIGABRT), "{st:?} {err}");
        assert_eq!(left, Vec::<String>::new());
    }

    #[test]
    fn a_write_takes_every_safe_flag_but_the_protocol_pins() {
        let (kept, pins) = SAFE.split_at(WRITE_SAFE);
        assert!(kept.iter().all(|f| !f.starts_with("protocol.")), "{kept:?}");
        assert!(kept.contains(&"core.hooksPath=/dev/null"), "{kept:?}");
        assert!(pins.chunks(2).all(|p| p[0] == "-c" && p[1].starts_with("protocol.")), "{pins:?}");
    }

    fn specs(lens: &[usize]) -> Vec<OsString> {
        lens.iter().map(|n| OsString::from("p".repeat(*n))).collect()
    }

    fn sizes(b: &[&[OsString]]) -> Vec<Vec<usize>> {
        b.iter().map(|r| r.iter().map(|s| s.len()).collect()).collect()
    }

    /// A table row: its name, the spec lengths, the run lengths wanted.
    type Row = (&'static str, &'static [usize], &'static [&'static [usize]]);

    #[test]
    fn batches_cut_in_order_under_the_budget() {
        // each spec costs its length + 1 + 8 on a 64-bit target: 7 bytes cost 16
        let rows: [Row; 5] = [
            ("no specs, no runs", &[], &[]),
            ("all fit in one", &[7, 7], &[&[7, 7]]),
            ("exactly the budget", &[7, 7, 7, 7], &[&[7, 7, 7, 7]]),
            ("one past it starts a run", &[7, 7, 7, 7, 7], &[&[7, 7, 7, 7], &[7]]),
            ("an oversize spec goes alone", &[7, 100, 7], &[&[7], &[100], &[7]]),
        ];
        for (name, lens, want) in rows {
            let want: Vec<Vec<usize>> = want.iter().map(|r| r.to_vec()).collect();
            assert_eq!(sizes(&batches(&specs(lens), 64)), want, "{name}");
        }
    }

    /// A throwaway repo under the temp dir, removed on drop.
    struct Repo(PathBuf);

    impl Repo {
        fn new(tag: &str) -> Repo {
            let name = format!("cockpit-gitsafe-unit-{tag}-{}", std::process::id());
            let d = std::env::temp_dir().join(name);
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            let r = Repo(d);
            r.git(&["init", "-q", "-b", "main"]);
            r
        }

        fn git(&self, args: &[&str]) -> Vec<u8> {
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
            o.stdout
        }

        /// `n` files under `top/`, file i holding i lines, committed.
        fn committed(tag: &str, n: usize) -> Repo {
            let r = Repo::new(tag);
            std::fs::create_dir_all(r.0.join("top")).unwrap();
            for i in 1..=n {
                std::fs::write(r.0.join(format!("top/file-{i:03}")), "x\n".repeat(i)).unwrap();
            }
            r.git(&["add", "-A"]);
            r.git(&["commit", "-q", "-m", "one"]);
            r
        }

        fn stat(&self) -> Option<Stat> {
            let root = self.0.display().to_string();
            tree_stat(&root, &self.0.join(".git").display().to_string()).ok()
        }

        /// What plain git says: deleted lines off `diff HEAD`, files off `ls-files -o`.
        fn reference(&self) -> (u64, u64, u64) {
            let numstat = String::from_utf8(self.git(&["diff", "HEAD", "--numstat"])).unwrap();
            let field = |l: &str, k: usize| l.split('\t').nth(k).unwrap().parse::<u64>().unwrap();
            let col = |k: usize| numstat.lines().map(|l| field(l, k)).sum();
            let others = self.git(&["ls-files", "-o", "--exclude-standard", "-z"]);
            (col(0), col(1), others.split(|b| *b == 0).filter(|p| !p.is_empty()).count() as u64)
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    // 40 specs of 22 bytes, 31 as execve counts them, against a 256-byte budget: five diffs
    const FILES: usize = 40;

    #[test]
    fn the_fixture_crosses_the_lowered_budget() {
        let spec = OsString::from(":(literal)top/file-001");
        assert!(FILES * (spec.len() + 9) > 4 * ARGS_BUDGET, "too few files to batch");
    }

    /// Past ARGS_BUDGET the count's one diff takes no path list, so a staged rename
    /// still pairs its two ends there: a size bound with plain git's answer.
    #[test]
    fn a_staged_rename_past_the_budget_counts_what_git_does() {
        let r = Repo::committed("renamed", FILES);
        r.git(&["mv", "top/file-040", "top/renamed-040"]);
        for i in 1..FILES {
            let p = r.0.join(format!("top/file-{i:03}"));
            std::fs::write(&p, "x\n".repeat(i + 1)).unwrap();
        }
        let (add, del, new, _) = r.stat().expect("a stat");
        assert_eq!((add, del, new), r.reference());
        assert_eq!((add, del), ((FILES - 1) as u64, 0), "one line on each file, the rename paired");
    }

    #[test]
    fn a_plain_mv_past_the_budget_counts_what_git_does() {
        let r = Repo::committed("mv", FILES);
        std::fs::rename(r.0.join("top"), r.0.join("moved")).unwrap();
        let (add, del, new, _) = r.stat().expect("a stat");
        assert_eq!((add, del, new), r.reference());
        assert_eq!(del, (FILES * (FILES + 1) / 2) as u64, "every file's lines, each once");
    }

    #[test]
    fn a_path_named_twice_counts_once_as_on_one_command_line() {
        let r = Repo::committed("dup", FILES);
        // file-008 twice: sorted, the pair straddles the end of the first
        // batch of eight, so only the dedup keeps it to one diff
        let names: Vec<_> = (1..=FILES).chain([8]).map(|i| format!("top/file-{i:03}")).collect();
        let paths: Vec<&[u8]> = names.iter().map(|s| s.as_bytes()).collect();
        let root = r.0.display().to_string();
        let want = (FILES * (FILES + 1) / 2) as u64;
        assert_eq!(base_lines(&root, &[], false, &paths, Instant::now() + SCAN_WAIT), Ok(want));
    }

    #[test]
    fn a_rm_cached_past_the_budget_counts_what_git_does() {
        let r = Repo::committed("rmc", FILES);
        r.git(&["rm", "-rq", "--cached", "top"]);
        let (add, del, new, _) = r.stat().expect("a stat");
        assert_eq!((add, del, new), r.reference());
        assert_eq!(del, (FILES * (FILES + 1) / 2) as u64, "every file's lines, each once");
    }

    use super::BRANCH;

    #[test]
    fn git_said_gives_what_git_prints_and_how_it_failed() {
        let r = Repo::committed("said", 1);
        let dir = r.0.display().to_string();
        // a detached HEAD: exit 1, and nothing said
        r.git(&["checkout", "-q", "--detach"]);
        assert_eq!(git_said(&dir, &BRANCH), Err((Some(1), String::new())));
        // a trace variable writes on stderr, and the exit code still says detached
        let mut c = command(&dir, &[], None, &BRANCH);
        c.env("GIT_TRACE", "1");
        let (code, err) = said(c, PROBE_WAIT).unwrap_err();
        assert!(code == Some(1) && !err.is_empty(), "{code:?} {err}");
        r.git(&["symbolic-ref", "HEAD", "refs/heads/who-x"]);
        assert_eq!(git_said(&dir, &BRANCH), Ok("who-x\n".into()));
    }

    /// The command of every read in `dir`, told to speak German.
    fn german(dir: &Path, args: &[&str]) -> Command {
        let mut c = command(&dir.display().to_string(), &[], None, args);
        c.env("LC_ALL", "de_DE.UTF-8").env("LANG", "de_DE.UTF-8").env("LANGUAGE", "de");
        c
    }

    #[test]
    fn git_said_runs_git_in_c_over_the_locale_it_was_given() {
        // the env of the child alone: a write to this binary's env would reach the children of
        // every other test (#1206)
        let r = Repo::new("saidc");
        let lc = ["-c", r#"alias.lc=!printf %s "$LC_ALL""#, "lc"];
        assert_eq!(said(german(&r.0, &lc), PROBE_WAIT), Ok("C".into()));
        // a folder in no repository, in git's words: the ceiling keeps the search to the folder
        let plain = r.0.join("plain");
        std::fs::create_dir(&plain).unwrap();
        let mut c = german(&plain, &BRANCH);
        c.env("GIT_CEILING_DIRECTORIES", &r.0);
        let (code, err) = said(c, PROBE_WAIT).unwrap_err();
        assert_eq!(code, Some(128));
        assert!(err.starts_with("fatal: not a git repository"), "{err}");
    }

    #[test]
    fn said_names_the_signal_that_ended_git_and_the_error_of_one_that_cannot_start() {
        let mut killed = Command::new("sh");
        killed.args(["-c", "kill -KILL $$"]);
        assert_eq!(said(killed, PROBE_WAIT), Err((None, "git was killed by signal 9".into())));
        let gone = std::io::Error::from_raw_os_error(libc::ENOENT).to_string();
        assert_eq!(said(Command::new("/nonexistent/git"), PROBE_WAIT), Err((None, gone)));
    }
}
