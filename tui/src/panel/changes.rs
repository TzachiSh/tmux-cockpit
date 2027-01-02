//! What changed in a repo since the user last looked (#1000, task 2 of #935):
//! commits from git, PRs, issues and the branch's latest CI run from `gh`, as
//! a list built in plain code, so the model that explains it cannot make an
//! item up. The panel's Explain runs it off the drawing thread and marks the
//! list seen once each of its lines was on screen ([`super::look`], #935).
//!
//! - **Last seen.** Per repo, the HEAD sha and a time in seconds, in
//!   `$XDG_CACHE_HOME/tmux-cockpit/panel/seen/<key>`, mode 600 in a mode 700
//!   folder. `<key>` is [`repo_key`], a hash of the repo's absolute top-level
//!   path; the file holds no path, subject or title. A file that is missing,
//!   unreadable or malformed is nothing seen. Only [`mark_seen`] writes it;
//!   [`Collector::collect`] writes nothing.
//! - **Citations.** Every [`Item`] cites a 12-digit short sha, `#N` or a run
//!   id; one that does not is dropped, never shown.
//! - **Outside text.** Commit subjects, folder and file names, titles and
//!   workflow names go through [`redact_clean`] before they reach the list.
//! - **Quiet.** A failed git or gh call leaves its items out and adds one
//!   [`Note`]; nothing is printed and nothing panics.
use super::capture::{self, Ran};
use super::redact::redact_clean;
use crate::data::gitsafe::{self, Head, OnBranch, is_sha};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Items shown per kind, newest first; the rest are counted as "and K more".
/// The owner may change it.
pub const CAP: usize = 20;
/// Names on the folder line; the rest are counted as "and K more" (#1612).
/// The owner may change it.
pub const FOLDERS_SHOWN: usize = 6;
/// The shortest time between two gh refreshes of one repo, in seconds.
pub const REFRESH_SECS: u64 = 60;
/// GitHub search calls allowed in any 60 seconds, across repos.
pub const SEARCHES_PER_MINUTE: usize = 30;
/// A refresh searches twice: PRs and issues. The CI run is no search.
const SEARCHES_PER_REFRESH: usize = 2;
/// PRs or issues asked of gh at once; this many back counts as "K or more".
pub const GH_LIMIT: usize = 100;
/// Every git call of one collect, together.
pub const GIT_BUDGET: Duration = Duration::from_secs(1);
/// The gh calls of one refresh, run at once, together.
pub const GH_BUDGET: Duration = Duration::from_secs(5);
/// An item's text past this many chars is cut, after redaction.
const TEXT_MAX: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Commit,
    /// The last-seen sha is no longer behind HEAD: one item in place of commits.
    Rewritten,
    Pr,
    Issue,
    Ci,
}

const KINDS: [Kind; 5] = [Kind::Commit, Kind::Rewritten, Kind::Pr, Kind::Issue, Kind::Ci];

/// One cited fact. `cite` is 12 hex digits for a commit or a rewrite, `#N`
/// for a PR or an issue, a run id's digits for CI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub kind: Kind,
    pub cite: String,
    pub text: String,
}

/// How many of a kind were left out past [`CAP`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum More {
    Exactly(usize),
    /// gh returned [`GH_LIMIT`]: there may be more than this.
    AtLeast(usize),
}

/// Why part of the list is missing: one quiet line each, never an error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    NotARepo,
    GitTimedOut,
    /// A git call the list rests on failed other than by the budget (an exit
    /// git gives for no error of the repo's, or git never started): the
    /// commits are left out and last-seen stays, as with [`Note::GitTimedOut`]
    /// (#2271).
    GitFailed,
    /// The folder call ran past the git budget: the commits stay, their folder
    /// line is left out, and the list can still be marked seen.
    FoldersTimedOut,
    /// The folder call failed other than by the budget: as [`Note::FoldersTimedOut`]
    /// (#2271).
    FoldersFailed,
    /// The count of the commits past the cap ran past the git budget: the listed
    /// commits stay with `and 1 or more`, and the list can still be marked seen,
    /// as the commits listed are the same with or without it (#2275).
    CountTimedOut,
    /// The count past the cap failed, or gave no number: as
    /// [`Note::CountTimedOut`] (#2275).
    CountFailed,
    /// origin is not a github.com repo, so gh is never started.
    NoGithubRemote,
    NoGh,
    /// gh exited 4, its "authentication required".
    NotLoggedIn,
    GhTimedOut,
    GhSilent,
    /// Not JSON, or JSON of the wrong shape.
    GhUnreadable,
    GhFailed,
    /// A detached HEAD: no branch to ask CI about.
    NoBranch,
    /// The branch read ran past the git budget: the CI call is skipped, never asked about a
    /// detached HEAD (#2605).
    BranchTimedOut,
    /// The branch read failed: as [`Note::BranchTimedOut`] (#2605).
    BranchFailed,
    /// HEAD is `n` commits behind the last-seen sha `from` (its first 12 hex
    /// digits), which a ref still holds: a checkout back, no rewrite (#2267).
    MovedBack {
        n: u64,
        from: String,
    },
    /// This repo was refreshed under [`REFRESH_SECS`] ago with another last-seen time.
    Floor {
        again_in: u64,
    },
    /// [`SEARCHES_PER_MINUTE`] spent.
    SearchLimit {
        again_in: u64,
    },
}

impl std::fmt::Display for Note {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let gh = |f: &mut std::fmt::Formatter, why: &str| write!(f, "GitHub: {why}, left out");
        match self {
            Note::NotARepo => f.write_str("changes: not in a git work tree"),
            Note::GitTimedOut => f.write_str("git: took too long, commits left out"),
            Note::GitFailed => f.write_str("git: failed, commits left out"),
            Note::FoldersTimedOut => f.write_str("git: took too long, folders left out"),
            Note::FoldersFailed => f.write_str("git: failed, folders left out"),
            Note::CountTimedOut => f.write_str("git: took too long, count left out"),
            Note::CountFailed => f.write_str("git: failed, count left out"),
            Note::NoGithubRemote => gh(f, "origin is not a github.com repo"),
            Note::NoGh => gh(f, "no gh on PATH"),
            Note::NotLoggedIn => gh(f, "gh is not logged in"),
            Note::GhTimedOut => gh(f, "gh took too long"),
            Note::GhSilent => gh(f, "gh printed nothing"),
            Note::GhUnreadable => gh(f, "gh printed something unreadable"),
            Note::GhFailed => gh(f, "gh failed"),
            Note::NoBranch => f.write_str("GitHub: HEAD is detached, CI left out"),
            Note::BranchTimedOut => f.write_str("git: took too long, CI left out"),
            Note::BranchFailed => f.write_str("git: failed, CI left out"),
            Note::MovedBack { n, from } => {
                let s = if *n == 1 { "" } else { "s" };
                write!(f, "HEAD moved back {n} commit{s} from {from}")
            }
            Note::Floor { again_in } => {
                write!(f, "GitHub: checked under {REFRESH_SECS} s ago, again in {again_in} s")
            }
            Note::SearchLimit { again_in } => {
                let used = SEARCHES_PER_MINUTE;
                write!(f, "GitHub: {used} searches a minute used, again in {again_in} s")
            }
        }
    }
}

impl Note {
    /// Commits left out, by the budget or a failed call: last-seen stays where
    /// it was, so the next look lists them again (#2271).
    pub fn commits_left_out(&self) -> bool {
        matches!(self, Note::GitTimedOut | Note::GitFailed)
    }
}

/// What the last-seen file holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub head: String,
    /// Seconds since the epoch.
    pub at: u64,
}

/// One collect's answer. `key` and `head` are what [`mark_seen`] takes once
/// the user has seen the list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Changes {
    pub key: Option<String>,
    pub head: Option<String>,
    pub seen: Option<Seen>,
    pub items: Vec<Item>,
    pub more: Vec<(Kind, More)>,
    /// The top-level folders (`tui/`) and root files the listed commits
    /// touched, cleaned, the most commits first, then by name (#1612).
    pub touched: Vec<String>,
    /// The secrets the cleaning hid in what [`Changes::lines`] sends (#1633):
    /// the kept items' text and the folder names the folder line shows.
    pub hidden: usize,
    pub notes: Vec<Note>,
}

impl Changes {
    /// One line per item, each kind's "and K more" after its items, the folder
    /// line after the commits', then the notes.
    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![];
        for k in KINDS {
            for i in self.items.iter().filter(|i| i.kind == k) {
                out.push(match k {
                    Kind::Commit | Kind::Rewritten => format!("{} {}", i.cite, i.text),
                    Kind::Pr => format!("PR {} {}", i.cite, i.text),
                    Kind::Issue => format!("issue {} {}", i.cite, i.text),
                    Kind::Ci => format!("CI run {} {}", i.cite, i.text),
                });
            }
            for (_, m) in self.more.iter().filter(|(kind, _)| *kind == k) {
                out.push(match m {
                    More::Exactly(n) => format!("and {n} more"),
                    More::AtLeast(n) => format!("and {n} or more"),
                });
            }
            if k == Kind::Commit && !self.touched.is_empty() {
                out.push(self.folder_line());
            }
        }
        out.extend(self.notes.iter().map(Note::to_string));
        out
    }

    /// `in: tui/, docs/`, cut past [`FOLDERS_SHOWN`] names with a count. With
    /// commits cut past [`CAP`] it says the names are the listed commits' only.
    fn folder_line(&self) -> String {
        let cut = self.more.iter().any(|(k, _)| *k == Kind::Commit);
        let head = if cut {
            format!("in, for the {CAP} listed: ")
        } else {
            "in: ".to_string()
        };
        let (shown, rest) = self.touched.split_at(self.touched.len().min(FOLDERS_SHOWN));
        let line = format!("{head}{}", shown.join(", "));
        match rest.len() {
            0 => line,
            k => format!("{line} and {k} more"),
        }
    }

    /// `item` if it carries its kind's citation, counting the `hidden` secrets
    /// its text hid; dropped otherwise, and uncounted.
    fn push(&mut self, item: Item, hidden: usize) {
        if cited(item.kind, &item.cite) {
            self.items.push(item);
            self.hidden += hidden;
        }
    }
}

/// A short sha, `#N` or a run id, as `kind` needs.
pub fn cited(kind: Kind, cite: &str) -> bool {
    let all_digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let digits = |s: &str, max: usize| (1..=max).contains(&s.len()) && all_digits(s);
    match kind {
        Kind::Commit | Kind::Rewritten => cite.len() == 12 && is_hex(cite),
        Kind::Pr | Kind::Issue => {
            let n = cite.strip_prefix('#').unwrap_or_default();
            digits(n, 10) && !n.starts_with('0')
        }
        Kind::Ci => digits(cite, 20) && !cite.starts_with('0'),
    }
}

/// Lowercase hex digits only, as git writes an object name and the contracts an id (#1575).
pub fn is_hex(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Outside text as an item shows it, and the secrets it hid: redacted, then one
/// line, then cut. Redaction comes first, so a cut never splits a key into a run
/// too short to match.
fn clean(s: &str) -> (String, usize) {
    let (r, hidden) = redact_clean(s);
    let one: String = r.chars().map(|c| if c.is_whitespace() { ' ' } else { c }).collect();
    let one = one.trim();
    let text = match one.char_indices().nth(TEXT_MAX) {
        Some((i, _)) => format!("{}…", &one[..i]),
        None => one.to_string(),
    };
    (text, hidden)
}

/// [`super::prompts::fnv_from`] of the canonical top-level path, as 16 hex digits: the
/// last-seen file's name. Stable across builds, which std's hasher is not. It also ends the name of
/// the folder a project's saved templates are in (#3030), so a change to it hides them all.
pub fn repo_key(top: &str) -> String {
    let path = std::fs::canonicalize(top)
        .map(PathBuf::into_os_string)
        .unwrap_or_else(|_| top.into());
    let h = super::prompts::fnv_from(super::prompts::FNV_BASIS, path.as_encoded_bytes());
    format!("{h:016x}")
}

/// `tmux-cockpit/panel/seen` in the cache folder of [`crate::store::xdg_dir`]; `None` with
/// no cache folder, where nothing is seen and no mark is kept (#1597).
pub fn seen_dir() -> Option<PathBuf> {
    let var = |k| std::env::var(k).ok();
    let cache = crate::store::xdg_dir(var("XDG_CACHE_HOME").as_deref(), var("HOME").as_deref(), ".cache")?;
    Some(cache.join("tmux-cockpit/panel/seen"))
}

fn is_key(key: &str) -> bool {
    key.len() == 16 && is_hex(key)
}

/// The last-seen record for `key` under `store`; `None` for a missing,
/// unreadable or malformed file, and for anything there that is no file: a
/// FIFO, a device, a folder. Reads at most 200 bytes and never waits: a FIFO
/// opened without O_NONBLOCK waits for a writer (#1003). `store` is held to
/// the rule [`mark_seen`] writes by ([`crate::store::present_dir`]): a link,
/// another user's folder or one others can enter is read as nothing seen (#1934).
pub fn read_seen(store: &Path, key: &str) -> Option<Seen> {
    if !is_key(key) {
        return None;
    }
    if !matches!(crate::store::present_dir(store, crate::store::euid()), Ok(true)) {
        return None;
    }
    let mut opts = OpenOptions::new();
    let f = opts.read(true).custom_flags(libc::O_NONBLOCK).open(store.join(key)).ok()?;
    if !f.metadata().ok()?.is_file() {
        return None;
    }
    let mut b = Vec::new();
    f.take(200).read_to_end(&mut b).ok()?;
    let s = std::str::from_utf8(&b).ok()?.strip_suffix('\n')?;
    let (head, at) = s.split_once(' ')?;
    let at = at.bytes().all(|c| c.is_ascii_digit()).then(|| at.parse().ok()).flatten()?;
    is_sha(head).then(|| Seen { head: head.into(), at })
}

/// Records that the user saw the repo `key` at `head`, at `at` seconds: the
/// one write this module makes. Mode 600, replaced whole by a rename.
pub fn mark_seen(store: &Path, key: &str, head: &str, at: u64) -> std::io::Result<()> {
    let bad = |what: &str| std::io::Error::new(std::io::ErrorKind::InvalidInput, what.to_string());
    if !is_key(key) {
        return Err(bad("key must be 16 lowercase hex digits"));
    }
    if !is_sha(head) {
        return Err(bad("head must be a full lowercase sha"));
    }
    // a folder found is taken only when it is private, and never tightened (#1712)
    crate::store::own_leaf(store, crate::store::euid()).map_err(std::io::Error::other)?;
    // Threads of one process share the pid, so the counter keeps their temp names apart.
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = store.join(format!(".{key}.{}.{seq}", std::process::id()));
    let mut f = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    let done = f
        .write_all(format!("{head} {at}\n").as_bytes())
        .and_then(|()| std::fs::rename(&tmp, store.join(key)));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// `owner/repo` of a github.com remote URL: https, ssh or scp-like, with or
/// without `.git`. `None` for any other host or shape.
pub fn github_repo(url: &str) -> Option<String> {
    let rest = ["https://github.com/", "ssh://git@github.com/", "git@github.com:"]
        .iter()
        .find_map(|p| url.trim().strip_prefix(p))?;
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    owner_repo(rest.strip_suffix(".git").unwrap_or(rest))
}

/// What git is asked for the address of a repo's remote `origin`.
const ORIGIN: [&str; 3] = ["config", "--get", "remote.origin.url"];
/// How long [`origin`] waits for git.
const ORIGIN_BUDGET: Duration = Duration::from_secs(1);

/// The address of the remote `origin` of the repo that the folder `dir` is in. None with no such remote, and when git gives
/// no answer in time. The repo's config runs nothing ([`capture::spawn_git`]).
pub(crate) fn origin(dir: &str) -> Option<String> {
    let git = Path::new(dir).is_absolute().then(|| capture::spawn_git(dir, &[], &ORIGIN))?;
    let said = capture::wait(git, Instant::now() + ORIGIN_BUDGET).ok()?;
    Some(said.trim().to_string()).filter(|u| !u.is_empty())
}

/// `text` when it is an `owner/repo` of github.com and nothing else.
pub(crate) fn owner_repo(text: &str) -> Option<String> {
    let (owner, repo) = text.split_once('/')?;
    let byte = |b: u8| b.is_ascii_alphanumeric() || b"-_.".contains(&b);
    let part = |s: &str| !s.is_empty() && !s.starts_with(['.', '-']) && s.bytes().all(byte);
    (part(owner) && part(repo)).then(|| format!("{owner}/{repo}"))
}

/// `secs` as `2026-11-13T10:00:00Z`, the form a GitHub search takes.
pub fn utc(secs: u64) -> String {
    // Howard Hinnant's civil_from_days.
    let z = (secs / 86_400) as i64 + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let t = secs % 86_400;
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", t / 3600, t % 3600 / 60, t % 60)
}

/// How gh is started. The panel's is `gh` found by PATH; a test's is its own
/// stand-in by full path, with the PATH the spawn sees set to the rig's.
#[derive(Clone, Debug)]
pub struct Gh {
    pub program: OsString,
    /// The PATH the spawn sees; `None` keeps the panel's.
    pub path: Option<OsString>,
    pub budget: Duration,
}

impl Gh {
    pub fn from_env() -> Gh {
        Gh {
            program: "gh".into(),
            path: None,
            budget: GH_BUDGET,
        }
    }

    /// `gh <args> -R github.com/<repo>`, from `/`, so it never runs git in the
    /// user's repo, whose config could run code. No prompt, no update check.
    fn spawn(&self, args: &[&str], repo: &str) -> std::io::Result<capture::Git> {
        let repo = format!("github.com/{repo}");
        self.start(&[args, &["-R", &repo]].concat())
    }

    /// `gh <args>`, from `/` as [`Gh::spawn`] has it.
    pub(crate) fn start(&self, args: &[&str]) -> std::io::Result<capture::Git> {
        let mut c = Command::new(&self.program);
        c.args(args)
            .current_dir("/")
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("NO_COLOR", "1")
            .env_remove("GH_REPO");
        if let Some(p) = &self.path {
            c.env("PATH", p);
        }
        capture::bounded(c, capture::ErrOut::Null)
    }
}

/// A refresh's GitHub part, kept for [`REFRESH_SECS`].
#[derive(Clone)]
struct Fetched {
    at: u64,
    since: Option<u64>,
    /// The branch read it was asked with, [`ci_branch`]'s answer: a kept part serves only the
    /// same answer, so a checkout or a branch read that came back shows no CI row or git note
    /// of the read before (#2625).
    branch: Result<Option<String>, Note>,
    items: Vec<Item>,
    more: Vec<(Kind, More)>,
    /// What the cleaning hid in `items`, as [`Changes::hidden`] counts it.
    hidden: usize,
    note: Option<Note>,
}

/// Keeps the refresh limits between calls: the panel holds one for its life.
/// The limits are this process's; a new panel starts with none spent.
pub struct Collector {
    pub gh: Gh,
    pub git_budget: Duration,
    /// Where the last-seen files are: [`seen_dir`] in the panel, none without it.
    pub store: Option<PathBuf>,
    /// Seconds since the epoch; a test's own clock.
    clock: Box<dyn Fn() -> u64 + Send>,
    fetched: HashMap<String, Fetched>,
    searches: VecDeque<u64>,
}

impl Collector {
    pub fn new(gh: Gh, store: Option<PathBuf>, clock: Box<dyn Fn() -> u64 + Send>) -> Collector {
        Collector {
            gh,
            git_budget: GIT_BUDGET,
            store,
            clock,
            fetched: HashMap::new(),
            searches: VecDeque::new(),
        }
    }

    pub fn from_env() -> Collector {
        let now = || {
            let since = SystemTime::now().duration_since(UNIX_EPOCH);
            since.map(|d| d.as_secs()).unwrap_or(0)
        };
        Collector::new(Gh::from_env(), seen_dir(), Box::new(now))
    }

    /// Seconds since the epoch, by the clock the floor reads.
    pub fn now(&self) -> u64 {
        (self.clock)()
    }

    /// The list for the repo `dir` is in; `dir` must be absolute, as `git -C ""`
    /// would read the cwd's repo. Blocks for at most the git budget plus the gh
    /// budget, so the panel calls it off its drawing thread.
    pub fn collect(&mut self, dir: &str) -> Changes {
        let mut c = Changes::default();
        let end = Instant::now() + self.git_budget;
        let top = Path::new(dir)
            .is_absolute()
            .then(|| capture::toplevel(dir, self.git_budget))
            .flatten();
        let Some(top) = top else {
            c.notes.push(Note::NotARepo);
            return c;
        };
        let key = repo_key(&top);
        c.seen = self.store.as_deref().and_then(|s| read_seen(s, &key));
        let branch = capture::spawn_git(&top, &[], &gitsafe::BRANCH);
        let url = capture::spawn_git(&top, &[], &ORIGIN);
        // HEAD by the one reading of it (#2277), inside the same budget
        let head = gitsafe::head(|a| match capture::wait(capture::spawn_git(&top, &[], a), end) {
            Ran::Ok(s) => Ok((Some(0), s.into_bytes())),
            Ran::Failed(code) => Ok((code, vec![])),
            Ran::TimedOut => Err(()),
        });
        let wait = |g| capture::wait(g, end);
        let (branch, url) = (wait(branch), wait(url));
        match head {
            Err(()) => c.notes.push(Note::GitTimedOut),
            Ok(Head::Commit(h)) => {
                c.head = Some(h);
                commits(&mut c, &top, end);
            }
            Ok(Head::Unborn) => {} // no commits yet
            Ok(Head::Failed) => c.notes.push(Note::GitFailed),
        }
        c.key = Some(key.clone());
        let Some(repo) = url.ok().as_deref().and_then(github_repo) else {
            c.notes.push(Note::NoGithubRemote);
            return c;
        };
        let branch = ci_branch(branch);
        let br = branch.as_ref().map(|b| b.as_deref()).map_err(Clone::clone);
        let f = self.github(&key, &repo, br, c.seen.as_ref().map(|s| s.at));
        c.items.extend(f.items);
        c.more.extend(f.more);
        c.hidden += f.hidden;
        c.notes.extend(f.note);
        c
    }

    /// The GitHub part: the one kept from under [`REFRESH_SECS`] ago when its
    /// `since` and branch read match, else a refresh if the floor and the search limit allow.
    fn github(&mut self, key: &str, repo: &str, br: Result<Option<&str>, Note>, since: Option<u64>) -> Fetched {
        let now = (self.clock)();
        let mut f = Fetched {
            at: now,
            since,
            branch: br.clone().map(|b| b.map(str::to_string)),
            items: vec![],
            more: vec![],
            hidden: 0,
            note: None,
        };
        if let Some(old) = self.fetched.get(key) {
            let age = now.saturating_sub(old.at);
            if age < REFRESH_SECS {
                if old.since == since && old.branch == f.branch {
                    return old.clone();
                }
                f.note = Some(Note::Floor {
                    again_in: REFRESH_SECS - age,
                });
                return f;
            }
        }
        // a stamp ahead of a clock that went back stays: the limit errs toward fewer calls
        self.searches.retain(|&t| now.saturating_sub(t) < 60);
        if self.searches.len() + SEARCHES_PER_REFRESH > SEARCHES_PER_MINUTE {
            let oldest = self.searches.front().copied().unwrap_or(now);
            f.note = Some(Note::SearchLimit {
                again_in: 60 - now.saturating_sub(oldest),
            });
            return f;
        }
        self.searches.extend([now; SEARCHES_PER_REFRESH]);
        refresh(&self.gh, &mut f, repo, br, since);
        self.fetched.insert(key.to_string(), f.clone());
        f
    }
}

/// The commits since the last-seen sha: those on HEAD and not behind that sha.
/// One [`Kind::Rewritten`] item instead when no ref holds that sha any more.
/// A sha another branch still holds is no rewrite, only a checkout (#1003).
fn commits(c: &mut Changes, top: &str, end: Instant) {
    let head = c.head.clone().unwrap_or_default();
    let range = match &c.seen {
        Some(s) if s.head == head => return,
        Some(s) => {
            let args = ["merge-base", "--is-ancestor", &s.head, &head];
            let behind = match capture::wait(capture::spawn_git(top, &[], &args), end) {
                Ran::Ok(_) => true,
                Ran::Failed(Some(1)) => false,
                Ran::TimedOut => return c.notes.push(Note::GitTimedOut),
                // git exits 128 for a sha it does not have too: ask whether it has it.
                // git-cat-file(1) promises only this for -e: "Exit with zero status if
                // <object> exists and is a valid object. If <object> is of an invalid
                // format, exit with non-zero status and emit an error on stderr." The 1 is
                // git's source, v2.53.0: builtin/cat-file.c:162-165 sets ret to
                // !odb_has_object(..) for -e and :271 returns it, while die() exits 128
                // (usage.c:82-87). Checked with git 2.53.0: a missing 40-hex sha gives 1
                // and no stderr. The never-in-the-repo row holds this on each CI image.
                Ran::Failed(_) => match capture::wait(capture::spawn_git(top, &[], &["cat-file", "-e", &s.head]), end) {
                    // missing: the rewrite item
                    Ran::Failed(Some(1)) => {
                        let item = rewritten(s);
                        return c.push(item, 0);
                    }
                    Ran::TimedOut => return c.notes.push(Note::GitTimedOut),
                    _ => return c.notes.push(Note::GitFailed),
                },
            };
            if !behind {
                let one = ["--count=1", "--format=%(objectname)"];
                let args = [&["for-each-ref"][..], &one, &["--contains", &s.head]].concat();
                match capture::wait(capture::spawn_git(top, &[], &args), end) {
                    Ran::Ok(refs) if !refs.trim().is_empty() => {
                        if moved_back(&mut c.notes, top, &s.head, &head, end) {
                            return;
                        }
                    }
                    Ran::TimedOut => return c.notes.push(Note::GitTimedOut),
                    // the check above answered, so git has the sha: this failure is git's
                    Ran::Failed(_) => return c.notes.push(Note::GitFailed),
                    // no ref holds it
                    Ran::Ok(_) => {
                        let item = rewritten(s);
                        return c.push(item, 0);
                    }
                }
            }
            format!("{}..{head}", s.head)
        }
        None => head,
    };
    let n = format!("--max-count={}", CAP + 1);
    let args = ["log", "-z", "--no-decorate", "--format=%H%x1f%s", &n, &range];
    let log = capture::spawn_git(top, &[], &args);
    let count = capture::spawn_git(top, &[], &["rev-list", "--count", &range]);
    // The listed commits' files, in a call of its own so its failure costs only
    // the folder line (#1612). No rename detection: a move touches both folders,
    // and no blob is read. --root: a repo's log.showRoot cannot hide the root's.
    let cap = format!("--max-count={CAP}");
    let files = ["log", "-z", "--no-renames", "--root", "--name-only", "--format=%x00", &cap, &range];
    let names = capture::spawn_git(top, &[], &files);
    let (log, count) = (capture::wait(log, end), capture::wait(count, end));
    let log = match log {
        Ran::Ok(s) => s,
        Ran::TimedOut => return c.notes.push(Note::GitTimedOut),
        Ran::Failed(_) => return c.notes.push(Note::GitFailed),
    };
    let all: Vec<(Item, usize)> = log
        .split('\0')
        .filter_map(|r| r.trim_start_matches('\n').split_once('\x1f'))
        .map(|(sha, subject)| {
            let (text, hidden) = clean(subject);
            let (kind, cite) = (Kind::Commit, sha.get(..12).unwrap_or_default().to_string());
            (Item { kind, cite, text }, hidden)
        })
        .collect();
    let listed = all.len();
    for (i, hidden) in all.into_iter().take(CAP) {
        c.push(i, hidden);
    }
    // The count matters only past the cap. With no number the listed commits are
    // the same, so its notes leave the mark free, as the folder notes do (#2275).
    let total = match count {
        Ran::Ok(n) => n.trim().parse::<usize>().map_err(|_| Note::CountFailed),
        Ran::TimedOut => Err(Note::CountTimedOut),
        Ran::Failed(_) => Err(Note::CountFailed),
    };
    match total {
        Ok(t) if t > CAP => c.more.push((Kind::Commit, More::Exactly(t - CAP))),
        Err(note) if listed > CAP => {
            c.more.push((Kind::Commit, More::AtLeast(1)));
            c.notes.push(note);
        }
        _ => {}
    }
    match capture::wait(names, end) {
        Ran::Ok(s) => {
            let (folders, folders_hidden) = touched(&s);
            c.touched = folders;
            c.hidden += folders_hidden;
        }
        Ran::TimedOut => c.notes.push(Note::FoldersTimedOut),
        // a treeless clone, say: the line is left out, and the list says so
        Ran::Failed(_) => c.notes.push(Note::FoldersFailed),
    }
}

/// A HEAD that is an ancestor of the last-seen sha `from`: no commit is new,
/// so one [`Note::MovedBack`] counts the commits it went back, and `true` ends
/// the listing. `false` for a HEAD on another line, whose own commits are
/// listed, git having answered no (exit 1). A check or count that runs past
/// the budget leaves the git note, one that fails otherwise the failed-git
/// note (#2271), and either ends the listing (#2267). It takes the notes
/// alone, as `from` borrows the last-seen record.
fn moved_back(notes: &mut Vec<Note>, top: &str, from: &str, head: &str, end: Instant) -> bool {
    let args = ["merge-base", "--is-ancestor", head, from];
    match capture::wait(capture::spawn_git(top, &[], &args), end) {
        Ran::Ok(_) => {}
        Ran::TimedOut => {
            notes.push(Note::GitTimedOut);
            return true;
        }
        // 1 is git's "no"; any other failure is no answer, so nothing is listed
        Ran::Failed(Some(1)) => return false,
        Ran::Failed(_) => {
            notes.push(Note::GitFailed);
            return true;
        }
    }
    let range = format!("{head}..{from}");
    match capture::wait(capture::spawn_git(top, &[], &["rev-list", "--count", &range]), end) {
        Ran::Ok(out) => match out.trim().parse() {
            Ok(n) => notes.push(Note::MovedBack {
                n,
                from: from[..12].to_string(),
            }),
            // exit 0 with no number is no answer either (#2275)
            Err(_) => notes.push(Note::GitFailed),
        },
        Ran::TimedOut => notes.push(Note::GitTimedOut),
        Ran::Failed(_) => notes.push(Note::GitFailed),
    }
    true
}

/// The item for a last-seen sha that no ref holds, or that git does not have.
fn rewritten(s: &Seen) -> Item {
    let text = format!("history rewritten since {}", utc(s.at));
    let cite = s.head[..12].to_string();
    let kind = Kind::Rewritten;
    Item { kind, cite, text }
}

/// The top-level entries in `log -z --name-only --format=%x00` output: an
/// empty field opens each commit, as no path is empty, and git puts a newline
/// before a commit's first path. A folder keeps its `/`, a root file is its
/// name. Counted once a commit, the most commits first, then by name; each
/// name is cleaned once, not once a path. With them, the secrets the cleaning
/// hid in the names the folder line shows ([`FOLDERS_SHOWN`]).
fn touched(out: &str) -> (Vec<String>, usize) {
    let mut raw: HashMap<(&str, bool), usize> = HashMap::new();
    let mut commit: HashSet<(&str, bool)> = HashSet::new();
    let mut first = true;
    for f in out.split('\0').chain([""]) {
        if f.is_empty() {
            for t in commit.drain() {
                *raw.entry(t).or_default() += 1;
            }
            first = true;
            continue;
        }
        let f = if first { f.strip_prefix('\n').unwrap_or(f) } else { f };
        first = false;
        commit.insert(match f.split_once('/') {
            Some((dir, _)) => (dir, true),
            None => (f, false),
        });
    }
    // each shown name: the commits that touched it and the secrets its cleaning hid
    let mut shown: HashMap<String, (usize, usize)> = HashMap::new();
    for ((name, dir), n) in raw {
        let slash = if dir { "/" } else { "" };
        let (name, hidden) = clean(name);
        let e = shown.entry(format!("{name}{slash}")).or_default();
        (e.0, e.1) = (e.0 + n, e.1 + hidden);
    }
    let mut all: Vec<(String, (usize, usize))> = shown.into_iter().collect();
    all.sort_by(|a, b| b.1.0.cmp(&a.1.0).then_with(|| a.0.cmp(&b.0)));
    // only the names the folder line shows send what they hid (#1633)
    let hidden = all.iter().take(FOLDERS_SHOWN).map(|(_, (_, h))| h).sum();
    (all.into_iter().map(|(t, _)| t).collect(), hidden)
}

/// The branch the CI call asks about, by gitsafe's one reading of [`gitsafe::BRANCH`]: `None`
/// on a detached HEAD, and the note saying why when the read failed or ran past the budget
/// (#2605).
fn ci_branch(r: Ran) -> Result<Option<String>, Note> {
    match capture::on_branch(r) {
        Ran::Ok(OnBranch::Named(b)) => Ok(Some(b)),
        Ran::Ok(OnBranch::Detached) => Ok(None),
        Ran::Failed(_) => Err(Note::BranchFailed),
        Ran::TimedOut => Err(Note::BranchTimedOut),
    }
}

/// The three gh calls, started at once under one deadline; the first failure
/// in order is the one note. `branch` is [`ci_branch`]'s answer.
fn refresh(gh: &Gh, f: &mut Fetched, repo: &str, branch: Result<Option<&str>, Note>, since: Option<u64>) {
    let query = match since {
        Some(t) => format!("updated:>={} sort:updated-desc", utc(t)),
        None => "sort:updated-desc".to_string(),
    };
    let limit = GH_LIMIT.to_string();
    let list = |what: &str| {
        let head = [what, "list", "--state", "all", "--limit", &limit];
        let args = [&head[..], &["--search", &query, "--json", "number,title,updatedAt"]].concat();
        gh.spawn(&args, repo)
    };
    let (prs, issues) = (list("pr"), list("issue"));
    let fields = "databaseId,workflowName,status,conclusion";
    let run_args = |b| ["run", "list", "--branch", b, "--limit", "1", "--json", fields];
    let run = branch.clone().ok().flatten().map(|b| gh.spawn(&run_args(b), repo));
    let end = Instant::now() + gh.budget;
    let mut notes = vec![];
    let mut read = |g| match outcome(g, end) {
        Ok(v) => Some(v),
        Err(n) => {
            notes.push(n);
            None
        }
    };
    let (prs, issues) = (read(prs), read(issues));
    let run = run.and_then(&mut read);
    // in the run's place, so a failed list call still comes first
    match branch {
        Ok(Some(_)) => {}
        Ok(None) => notes.push(Note::NoBranch),
        Err(n) => notes.push(n),
    }
    let mut c = Changes::default();
    numbered(&mut c, Kind::Pr, prs);
    numbered(&mut c, Kind::Issue, issues);
    if let Some(r) = run.as_ref().and_then(|v| v.as_array()).and_then(|a| a.first()) {
        let s = |k: &str| r.get(k).and_then(|v| v.as_str()).unwrap_or("");
        let state = if s("conclusion").is_empty() { s("status") } else { s("conclusion") };
        let cite = r
            .get("databaseId")
            .and_then(|v| v.as_u64())
            .map(|n| n.to_string())
            .unwrap_or_default();
        let (kind, (text, hidden)) = (Kind::Ci, clean(&format!("{}: {state}", s("workflowName"))));
        c.push(Item { kind, cite, text }, hidden);
    }
    f.items = c.items;
    f.more = c.more;
    f.hidden = c.hidden;
    let first = |n: &Note| notes.contains(n).then(|| n.clone());
    f.note = first(&Note::NoGh).or_else(|| notes.first().cloned());
}

/// What one gh call gave: a JSON array, or the note saying why not.
fn outcome(g: std::io::Result<capture::Git>, end: Instant) -> Result<serde_json::Value, Note> {
    let g = g.map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Note::NoGh
        } else {
            Note::GhFailed
        }
    })?;
    match capture::wait(Some(g), end) {
        Ran::TimedOut => Err(Note::GhTimedOut),
        Ran::Failed(Some(4)) => Err(Note::NotLoggedIn),
        Ran::Failed(_) => Err(Note::GhFailed),
        Ran::Ok(s) if s.trim().is_empty() => Err(Note::GhSilent),
        Ran::Ok(s) => serde_json::from_str::<serde_json::Value>(&s)
            .ok()
            .filter(|v| v.is_array())
            .ok_or(Note::GhUnreadable),
    }
}

/// PRs or issues from gh's array, newest update first, at most [`CAP`].
fn numbered(c: &mut Changes, kind: Kind, v: Option<serde_json::Value>) {
    let Some(serde_json::Value::Array(rows)) = v else {
        return;
    };
    let mut all: Vec<(String, Item, usize)> = rows
        .iter()
        .map(|r| {
            let s = |k: &str| r.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
            let cite = r
                .get("number")
                .and_then(|v| v.as_u64())
                .map(|n| format!("#{n}"))
                .unwrap_or_default();
            let (text, hidden) = clean(&s("title"));
            (s("updatedAt"), Item { kind, cite, text }, hidden)
        })
        .filter(|(_, i, _)| cited(kind, &i.cite))
        .collect();
    all.sort_by(|a, b| b.0.cmp(&a.0));
    let total = all.len();
    for (_, i, n) in all.into_iter().take(CAP) {
        c.push(i, n);
    }
    if rows.len() >= GH_LIMIT {
        c.more.push((kind, More::AtLeast(total.saturating_sub(CAP))));
    } else if total > CAP {
        c.more.push((kind, More::Exactly(total - CAP)));
    }
}
