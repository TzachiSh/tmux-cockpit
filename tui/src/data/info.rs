//! What the info screen shows about one pane (#252): the facts, read once. The
//! git root and the review base are ports of tmux-review's `git_root` and
//! `review_base`, so the screen and `prefix r` name the same tree and base, and say a git
//! read that failed where tmux-review does (#2572).
use super::gitsafe::{Head, NotRun, PROBE_WAIT, SCAN_WAIT, head, in_no_repo, run_by, timed_out};
use super::workdir::Source;
use crate::pick::clean;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// One transcript row: `doing`, `said` or `asked`, its text, and its age in seconds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Doing {
    pub kind: String,
    pub text: String,
    pub age: Option<u64>,
}

/// The review base: the rev, the label and the mode that held.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Base {
    pub rev: String,
    pub label: String,
    pub mode: String,
}

/// The review base as HEAD allows it (#2277): none, a git read of HEAD or the base that failed
/// (#2572), git did not answer in time (#2367), or a base. A failed or timed-out read has no base
/// to show.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum BaseRead {
    /// no repo, or no commit yet
    #[default]
    Absent,
    /// a git read of HEAD or of the base ended in an exit that is no answer, a signal, or never
    /// started (#2572)
    Failed,
    /// git did not answer HEAD or the base's reads within this wait, and was killed (#2367)
    TimedOut(Duration),
    /// the wait for HEAD's or the base's git failed, in these words (#2459)
    WaitFailed(String),
    Base(Base),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub id: String,
    pub wher: String,
    pub cmd: String,
    pub cwd: String,
    /// `@cockpit_dir` when set
    pub dir: Option<String>,
    pub dir_missing: bool,
    /// the dir the board's git facts use, by its rule and candidates (#452, #1355):
    /// `workdir::choose`. `root` follows it (#500). Not
    /// cleaned, since `info --json` hands it to scripts and the screen cleans it,
    /// but decoded as lossy UTF-8 like every tmux read.
    pub work: String,
    /// which candidate `work` is, as `cockpit-tui workdir --source` names it
    pub source: Source,
    pub root: String,
    /// the name of the project, as the board's find has it, when `root` does not end in it: a worktree's
    /// own folder does not name its repo
    pub project: Option<String>,
    /// the branch `work` is on ([`branch_at`](super::fleet::branch_at)), none on a detached HEAD
    pub branch: Option<String>,
    pub state: String,
    /// The second from which an agent that left something running counts ([`super::Pane::began`]), for its sign.
    pub began: Option<u64>,
    pub msg: String,
    /// the names of the choices, for `msg` that is an open AskUserQuestion's
    pub choices: Vec<String>,
    /// an agent pane: it has the `/btw` pointer, and a transcript to read
    pub agent: bool,
    /// #2976: the agent is not Claude Code's ([`Pane::other`](super::Pane::other)): it has neither
    pub other: bool,
    pub doing: Vec<Doing>,
    /// why `claude agents` could not say which transcript is the pane's (#2323)
    pub unlisted: Option<&'static str>,
    pub review: String,
    pub queued: String,
    /// by gitsafe's one reading of HEAD (#2277)
    pub base: BaseRead,
    pub sid: String,
    pub title: String,
    /// `@cockpit_desc`
    pub desc: String,
    /// the version that runs, as the screen says it, and as `info --text` does
    pub tui: [String; 2],
    /// #460: (`@cockpit_job_name`, `@cockpit_job`), the background job the poller
    /// bound this viewer pane to; `None` when unbound
    pub job: Option<(String, String)>,
    /// the review dir, its count of comments not sent yet and of those delivered; `None` when absent
    pub rev_dir: Option<(String, usize, usize)>,
    /// how the title names the pane (#1407); `None` when tmux did not say
    pub label: Option<crate::data::Label>,
}

/// tmux-review's `git_root`'s three answers (#2572).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitRoot {
    /// the worktree's top, or the dir itself where git printed nothing, as the shell's
    /// `${root:-$dir}`
    Root(String),
    /// git's 128 with no `.git` on the walk up (gitsafe's `in_no_repo`)
    NotRepo,
    /// any other end: another exit, a signal, a git that never started, or a 128 with a `.git`
    /// above, a repo git refuses or cannot read
    CannotTell,
}

impl GitRoot {
    /// The folder the root row shows for `dir`, the one asked about: the top, or for no repo
    /// the dir itself, as the shell's `git_root` prints it. `Err` in the shell's words for
    /// [`GitRoot::CannotTell`].
    pub fn shown(self, dir: &str) -> Result<String, String> {
        match self {
            GitRoot::Root(r) => Ok(r),
            GitRoot::NotRepo => Ok(dir.to_string()),
            GitRoot::CannotTell => Err(format!("git could not read the repo at {dir}")),
        }
    }
}

/// tmux-review's `git_root` for `dir`, by its rule: exit 0 is the top, 128 with no `.git` on
/// the walk up is no repo, and any other end cannot tell. `Err` when git does not answer within
/// [`PROBE_WAIT`] (#2367), or the wait for it failed (#2459).
pub fn git_root(dir: &str) -> Result<GitRoot, NotRun> {
    let (code, out) = run_by(dir, &[], None, &["rev-parse", "--show-toplevel"], Instant::now() + PROBE_WAIT)?;
    Ok(match code {
        Some(0) => {
            let out = String::from_utf8_lossy(&out);
            let out = out.trim_end_matches('\n');
            GitRoot::Root(if out.is_empty() { dir.to_string() } else { out.to_string() })
        }
        code if in_no_repo(dir, code) => GitRoot::NotRepo,
        _ => GitRoot::CannotTell,
    })
}

/// POSIX `cksum`: CRC-32 over the bytes, then the length, complemented.
pub fn cksum(data: &[u8]) -> u32 {
    let step = |mut crc: u32, b: u8| {
        crc ^= u32::from(b) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04C1_1DB7
            } else {
                crc << 1
            };
        }
        crc
    };
    let mut crc = data.iter().fold(0u32, |c, b| step(c, *b));
    let mut n = data.len();
    while n > 0 {
        crc = step(crc, (n & 0xff) as u8);
        n >>= 8;
    }
    !crc
}

/// The tmux server this process talks to, by tmux's own word: its socket, its pid and when it
/// started, in seconds. Not read from /proc: an agent's shell in a sandbox has a /proc of its
/// own, and its review must get the same name there (#3428).
pub(crate) struct Server {
    socket: String,
    pub(crate) pid: String,
    pub(crate) start: u64,
}

pub(crate) fn server() -> Result<Server, String> {
    let said = super::passed_on(&["socket_path", "pid", "start_time"])?;
    let [socket, pid, start] = &said[..] else {
        return Err("tmux did not say which server it is".into());
    };
    if !socket.starts_with('/') {
        return Err("tmux did not say where its socket is".into());
    }
    if pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) {
        return Err("tmux did not say its server's pid".into());
    }
    let start = start.parse().map_err(|_| "tmux did not say when its server started".to_string())?;
    Ok(Server {
        socket: socket.clone(),
        pid: pid.clone(),
        start,
    })
}

/// The name of pane `id` across tmux servers and their restarts (#3357, #3428):
/// [`crate::hook::review::socket_pane`] on the server this process talks to, then `-`, that
/// server's pid as [`crate::hook::review::key`] has it, `:` and its start. A pane id starts again at
/// `%0` with each server, so a later server on the same socket gets another name.
fn pane_key(s: &Server, id: &str) -> String {
    format!("{}-{}:{}", crate::hook::review::socket_pane(&s.socket, id), s.pid, s.start)
}

/// `review/` in [`crate::store::state_root`] (#1588). None with no state folder, where tmux-review keeps none.
fn review_root() -> Option<PathBuf> {
    let var = |k| std::env::var(k).ok();
    Some(crate::store::state_root(var("XDG_STATE_HOME").as_deref(), var("HOME").as_deref())?.join("review"))
}

/// The folder in `review/` that holds the review of pane `id`, by its [`pane_key`] and the repo root.
/// tmux-review asks for it with `cockpit-tui review-name`. The folder under that name comes first
/// when it is there, as it holds what the pane wrote last. Else a review that this server began
/// before #3428 is read where it is ([`before_mark`]). When both are there the old one is not
/// loaded and stays on disk, and docs/review.md says where.
fn session_dir(review: &std::path::Path, id: &str, root: &str) -> Result<PathBuf, String> {
    let (s, sum) = (server()?, cksum(root.as_bytes()));
    let old = review.join(format!("{}-{sum}", crate::hook::review::socket_pane(&s.socket, id)));
    let new = review.join(format!("{}-{sum}", pane_key(&s, id)));
    Ok(match !new.is_dir() && before_mark(&old, s.start) {
        true => old,
        false => new,
    })
}

/// 2027-01-15 UTC. A server that started at or after this is taken to run a cockpit whose reviews
/// have the server in their name, so a folder under the name of before #3428 is never its own.
/// Someone who updates only after this date keeps the old drafts on disk, and no pane loads them.
const OLD_NAME_UNTIL: u64 = 1_799_971_200;

/// #3428: whether `old`, a review folder named with no server in it, is this server's own. The
/// server started before [`OLD_NAME_UNTIL`] at `start`, and the folder or a file in it was written
/// since. Any other is an earlier server's, for a pane that is gone, and no pane gets it. One case
/// is still taken wrongly before that date: a review of the old version that is open when its
/// server is killed, with a new server within seconds, saves late under the old name.
///
/// This is the one name of before #3428 that is read. The owner's rule that saved drafts survive
/// an update allows it, and the issue records that. The reader goes on 2027-02-01.
fn before_mark(old: &std::path::Path, start: u64) -> bool {
    let inside = std::fs::read_dir(old).into_iter().flatten().flatten().map(|e| e.path());
    inside.chain([old.to_path_buf()]).any(|p| old_since(&p, start))
}

/// Whether `p`, which has a name of before #3428, was written by the server that started at `start` and still runs:
/// the server started before [`OLD_NAME_UNTIL`], and `p` was written since. The one rule for such names, here and
/// for the words in `panel/` ([`crate::kept::old_name`]).
pub(crate) fn old_since(p: &std::path::Path, start: u64) -> bool {
    let at = std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let at = at.and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok());
    start < OLD_NAME_UNTIL && at.is_some_and(|at| at.as_secs() >= start)
}

/// `cockpit-tui review-name %N [<root>]` (#3357), for tmux-review: with a root the pane's
/// review folder ([`session_dir`]), else its [`pane_key`].
/// Exit 0, 1 with the reason on stderr, and 2 for wrong arguments.
pub fn review_name_main(args: &[String]) -> i32 {
    let name = match args {
        [id] if crate::board::is_pane_id(id) => server().map(|s| pane_key(&s, id)),
        [id, root] if crate::board::is_pane_id(id) && !root.is_empty() => review_root()
            .ok_or_else(|| "no state folder: neither XDG_STATE_HOME nor HOME is an absolute path".to_string())
            .and_then(|review| {
                session_dir(&review, id, root)?
                    .into_os_string()
                    .into_string()
                    .map_err(|_| "the state folder's name is not UTF-8".into())
            }),
        _ => {
            crate::out::err_line("usage: cockpit-tui review-name %N [<root>]");
            return 2;
        }
    };
    match name {
        Ok(name) => {
            crate::out::line(name);
            0
        }
        Err(why) => {
            crate::out::err_line(format_args!("cockpit-tui: review-name: {why}"));
            1
        }
    }
}

/// The `--format` of [`review_base`]'s one `for-each-ref`: refname, sha, upstream, its track and
/// symref, tab-separated. [`default_refs`] reads the rows of the default branch's refs in it.
const REFS: &str = "--format=%(refname)%09%(objectname)%09%(upstream:short)%09%(upstream:track)%09%(symref:short)";

/// review-diff.sh's `review_base`, for `dir`: the first case that holds among
/// since-review, branch and uncommitted, starting at `mode`. `br` and `head`
/// are the branch and its sha when the caller already has them.
///
/// The upstream, else origin/HEAD's target, else main, else master: the shell
/// and this agree, so the screen names the base `prefix r` diffs against.
///
/// Every git it runs ends by one deadline, [`SCAN_WAIT`] from its start (#2367):
/// [`BaseRead::TimedOut`] when one runs past it, killed with its group. A read that ends in an
/// exit that is no answer, a signal or a git that never started is [`BaseRead::Failed`], never
/// empty output (#2572), as the shell's returns 1. merge-base's exit 1 is an answer: no merge
/// base, so the branch base does not hold.
pub fn review_base(dir: &str, mode: &str, br: &str, head: &str) -> BaseRead {
    match base_of(dir, mode, br, head) {
        Ok(b) => BaseRead::Base(b),
        Err(why) => why,
    }
}

/// [`review_base`]'s reads: `Err` holds the [`BaseRead`] of the first that gave no answer.
fn base_of(dir: &str, mode: &str, br: &str, head: &str) -> Result<Base, BaseRead> {
    let end = Instant::now() + SCAN_WAIT;
    // stdout of a git whose exit is one of `answers`
    let git = |args: &[&str], answers: &[i32]| match run_by(dir, &[], None, args, end) {
        Ok((Some(c), out)) if answers.contains(&c) => Ok(String::from_utf8_lossy(&out).into_owned()),
        Ok(_) => Err(BaseRead::Failed),
        Err(NotRun::Late) => Err(BaseRead::TimedOut(SCAN_WAIT)),
        Err(NotRun::WaitFailed(why)) => Err(BaseRead::WaitFailed(why)),
    };
    let mode = if mode.is_empty() { "auto" } else { mode };
    let mut br = br.to_string();
    if br.is_empty() {
        br = git(&["rev-parse", "--abbrev-ref", "HEAD"], &[0])?
            .trim_end_matches('\n')
            .to_string();
    }
    let mut head = head.to_string();
    let rname = format!("refs/cockpit/reviewed/{}", if br.is_empty() { "HEAD" } else { &br });
    let bref = format!("refs/heads/{br}");
    let rows = git(
        &[
            "for-each-ref",
            REFS,
            "--",
            &rname,
            &bref,
            "refs/remotes/origin/HEAD",
            "refs/heads/main",
            "refs/heads/master",
        ],
        &[0],
    )?;
    let (mut ckpt, mut bups, mut btrack) = (String::new(), String::new(), String::new());
    let mut rest = Vec::new();
    for l in rows.lines() {
        let mut f = l.split('\t');
        let (name, sha) = (f.next().unwrap_or(""), f.next().unwrap_or("").to_string());
        let (ups, track) = (f.next().unwrap_or("").to_string(), f.next().unwrap_or("").to_string());
        if name == rname {
            ckpt = sha;
        } else if name == bref {
            if head.is_empty() {
                head = sha;
            }
            (bups, btrack) = (ups, track);
        } else {
            rest.push(l);
        }
    }
    // The branch's own row is no rung: on main, main's row is the branch's.
    let (ohead, mainsha, mastersha) = default_refs(rest);
    let held = |rev: &str, label: &str, mode: &str| Base {
        rev: rev.into(),
        label: label.into(),
        mode: mode.into(),
    };
    if matches!(mode, "auto" | "since-review") && !ckpt.is_empty() {
        return Ok(held(&ckpt, "since last review", "since-review"));
    }
    if matches!(mode, "auto" | "since-review" | "branch") {
        let (up, upsha) = if !bups.is_empty() && btrack != "[gone]" {
            let s = if btrack.contains("ahead") { String::new() } else { head.clone() };
            (bups.clone(), s)
        } else {
            default_of(ohead, mainsha, mastersha).unwrap_or_default()
        };
        if !up.is_empty() && (head.is_empty() || upsha != head) {
            let mb = git(&["merge-base", &up, "HEAD"], &[0, 1])?.trim_end_matches('\n').to_string();
            if head.is_empty() {
                head = git(&["rev-parse", "HEAD"], &[0])?.trim_end_matches('\n').to_string();
            }
            if !mb.is_empty() && mb != head {
                return Ok(held(&mb, &format!("vs {up}"), "branch"));
            }
        }
    }
    Ok(held("HEAD", "uncommitted", "uncommitted"))
}

/// What the last commits of the tree in `dir`, on `branch`, are read from ([`super::gitsafe::last_commits`]): all of HEAD on
/// the default branch and in a repo with none, else only what the default branch does not have, as the rest is the work of
/// others. None when git gave no answer.
pub(super) fn own_commits(dir: &str, branch: &str) -> Option<String> {
    let refs = ["refs/remotes/origin/HEAD", "refs/heads/main", "refs/heads/master"];
    let args = [&["for-each-ref", REFS, "--"][..], &refs].concat();
    let (Some(0), out) = run_by(dir, &[], None, &args, Instant::now() + SCAN_WAIT).ok()? else {
        return None;
    };
    let rows = String::from_utf8_lossy(&out).into_owned();
    let (ohead, main, master) = default_refs(rows.lines());
    Some(match default_of(ohead, main, master) {
        Some((name, sha)) if name.strip_prefix("origin/").unwrap_or(&name) != branch => format!("{sha}..HEAD"),
        _ => "HEAD".into(),
    })
}

/// The first that is there among the three it is given, with its sha: origin/HEAD's target, else
/// main, else master. They are [`review_base`]'s rungs after the upstream. `ohead` is
/// origin/HEAD's `%(symref:short)` and sha, and the three come from [`default_refs`], so from the
/// rows its caller hands that parse: [`review_base`] holds back the branch's own row, so on main
/// with no origin/HEAD and a local master this is master. None when all three are empty.
fn default_of(ohead: (String, String), mainsha: String, mastersha: String) -> Option<(String, String)> {
    if !ohead.0.is_empty() {
        Some(ohead)
    } else if !mainsha.is_empty() {
        Some(("main".to_string(), mainsha))
    } else if !mastersha.is_empty() {
        Some(("master".to_string(), mastersha))
    } else {
        None
    }
}

/// origin/HEAD's `%(symref:short)` and sha, main's sha and master's sha, from `for-each-ref` rows
/// in [`REFS`]' format. A row of any other ref is skipped, and a ref with no row is empty.
fn default_refs<'a>(rows: impl IntoIterator<Item = &'a str>) -> ((String, String), String, String) {
    let (mut ohead, mut main, mut master) = ((String::new(), String::new()), String::new(), String::new());
    for l in rows {
        let f: Vec<&str> = l.split('\t').collect();
        let field = |i: usize| f.get(i).copied().unwrap_or_default().to_string();
        match f[0] {
            "refs/remotes/origin/HEAD" => ohead = (field(4), field(1)),
            "refs/heads/main" => main = field(1),
            "refs/heads/master" => master = field(1),
            _ => {}
        }
    }
    (ohead, main, master)
}

/// `1.2.3`, the version of the binary that runs, and that with its path. Both have the path and the version
/// `@cockpit_tui_version` asks for when that is another one. The row reads only those two, so it names
/// the condition and not the outcome: install.sh installs the pinned version only from a release
/// build that runs here, or from a source build when tui/Cargo.toml is that version (#2229).
/// Prefix U fetches only with `@cockpit_tui_fetch on`.
fn tui_row(want: &str) -> [String; 2] {
    let have = env!("CARGO_PKG_VERSION");
    let bin = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    let want = clean(want);
    let want = want.trim();
    let want = want.strip_prefix("cockpit-tui-").unwrap_or(want);
    let want = want.strip_prefix('v').unwrap_or(want);
    if !want.is_empty() && want != have {
        let other =
            format!("{have}  {bin}  (want {want} -- install.sh installs it only if its release build runs here or tui/ is that version)");
        [other.clone(), other]
    } else {
        [have.to_string(), format!("{have}  {bin}")]
    }
}

fn count(path: &std::path::Path) -> usize {
    std::fs::read_to_string(path).map_or(0, |s| s.lines().filter(|l| l.starts_with("## ")).count())
}

const SEP: char = '\u{1f}';

/// How many fields `gather`'s own `display-message` format has: tmux prints every one for a
/// pane that is there, so a row with fewer is no row of it (#1396). The format's parts are
/// an array of this length, so a part added or dropped does not compile until this changes.
pub const FORMAT_N: usize = 17;

/// Every fact for `pane`, in one tmux read. `Err` names a pane that is not
/// there: display-message exits 0 and expands to nothing for a missing id, so
/// the resolved id is the test, not the status.
pub fn gather(pane: &str) -> Result<Facts, String> {
    // A US byte inside a title, a message or a window name would shift every
    // later field: free-form values are blanked in the format, as data.rs FIELDS does.
    let q = super::blank_us;
    let parts: [String; FORMAT_N] = [
        "#{pane_id}".to_string(),
        format!("{}:#{{window_index}} {}", q("#{session_name}"), q("#{window_name}")),
        q("#{pane_current_command}"),
        q("#{pane_current_path}"),
        q("#{@cockpit_dir}"),
        q("#{@panestate}"),
        q("#{@panestate_msg}"),
        q("#{@cockpit_review}"),
        q("#{@cockpit_review_queued}"),
        q("#{@cockpit_session}"),
        q("#{@cockpit_title}"),
        // 11 was a glob test of the command; the board's own test decides now (#519)
        String::new(),
        q("#{@cockpit_tui_version}"),
        // #460: 13 and 14
        q("#{@cockpit_job}"),
        // a newline is a space: the job name keeps its own newline-only form, not clean_option!'s class
        format!("#{{s/\n/ /:{}}}", q("#{@cockpit_job_name}")),
        // #1267: 15, the bound job's session: the session of a pane that has none
        q("#{@cockpit_job_session}"),
        q("#{@cockpit_desc}"),
    ];
    let fmt = parts.join(&SEP.to_string());
    let out = super::tmux(&["display-message", "-p", "-t", pane, &fmt]).unwrap_or_default();
    let f: Vec<&str> = out.trim_end_matches('\n').split(SEP).collect();
    if f.len() < FORMAT_N || f[0].is_empty() {
        return Err(format!("no such pane {pane}"));
    }
    // #519: the board's agent test, off the board's own row, which the folder reads too (#2467).
    // One pass, so the row's agent test and the check of the agent list take one answer.
    let (row, listed) = {
        let _pass = super::ReadPass::begin();
        let row = super::pane_row(f[0]);
        (row, super::agents_read())
    };
    let mut x = Facts {
        id: f[0].into(),
        wher: clean(f[1]),
        cmd: clean(f[2]),
        cwd: clean(f[3]),
        state: clean(f[5]),
        msg: clean(f[6]),
        review: clean(f[7]),
        queued: clean(f[8]),
        // #1267: the session the transcript came from, as --json's: own, else the job's
        sid: match clean(f[9]) {
            s if s.is_empty() => clean(f[15]),
            s => s,
        },
        title: clean(f[10]),
        desc: clean(f[16]),
        agent: matches!(row, Ok(Some(_))),
        tui: tui_row(f[12]),
        job: match (clean(f[13]), clean(f[14]).trim().to_string()) {
            // the poller sets both in one call: a name with no id is no bind
            (id, name) if !name.is_empty() && !id.is_empty() => Some((name, id)),
            _ => None,
        },
        label: super::label_of(f[0]).ok(),
        ..Default::default()
    };
    // #2976: what a claude's hooks left is not the other agent's in front: the row has what is
    if let Ok(Some((p, _))) = &row
        && p.other
    {
        x.other = true;
        (x.state, x.msg) = (p.state.as_str().into(), clean(&p.msg));
        x.began = p.began().map(|b| b.0);
        if p.state == super::State::Behind {
            x.msg = clean(&crate::board::still_runs(p, super::sessions::now()));
        }
        (x.sid, x.title, x.desc) = (clean(&p.sess), String::new(), String::new());
    }
    if !f[4].is_empty() {
        x.dir = Some(clean(f[4]));
        x.dir_missing = !std::path::Path::new(f[4]).is_dir();
    }
    // `file` can ask `claude agents`: only an agent pane has a transcript to find
    let tr = if x.agent && !x.other {
        super::transcript::file(&x.id, f[3]).unwrap_or_else(|why| {
            x.unlisted = Some(why);
            None
        })
    } else {
        None
    };
    let more = row
        .as_ref()
        .ok()
        .and_then(|r| r.as_ref())
        .map_or_else(String::new, |(p, _)| p.and_more());
    // #1355: the folder by pane_work's rule (#2467), so the screen, `info --json` and `workdir
    // --source` name one folder and one source: an agent's off the board's candidates in the row
    // read above, any other pane's, or an agent's whose folder is not on disk, its @cockpit_dir
    // (f[4]) when that is a folder, else its cwd (f[3]). No second FIELDS read. A pane the row
    // takes for no agent's while the agent list is unread has no known folder, so no facts.
    let (w, _) = super::row_work(row, listed, f[4], f[3]).map_err(|why| format!("{why}, so the folder of {pane} is not known"))?;
    (x.work, x.source) = (w.dir, w.source);
    let (doing, ask) = tr.as_deref().map(doing_rows).unwrap_or_default();
    x.doing = doing;
    // #453: the hook's text is generic; an open question says what is owed
    if let Some((q, choices)) = ask.filter(|_| x.state == "needs-input") {
        (x.msg, x.choices) = (q, choices);
    }
    if x.state == "needs-input" && !x.msg.is_empty() {
        x.msg += &more;
    }
    // #500: root, base and the review dir follow the work dir, as `prefix r` does
    // once it reads `cockpit-tui workdir` (#499). No dir at all: git_root("") would
    // describe the caller's repo, not this pane's.
    let mut no_repo = false;
    let root = match x.work.as_str() {
        "" => String::new(),
        w => {
            let got = git_root(w);
            // #2660: a folder in no repo is its own root, with no base to read
            no_repo = matches!(got, Ok(GitRoot::NotRepo));
            let shown = match got {
                Ok(r) => r.shown(w),
                Err(NotRun::Late) => Err(timed_out(PROBE_WAIT)),
                Err(NotRun::WaitFailed(why)) => Err(why),
            };
            match shown {
                Ok(r) => r,
                // #2367, #2572: no root, so no base and no review dir to read: the row says why
                Err(why) => {
                    x.root = clean(&why);
                    return Ok(x);
                }
            }
        }
    };
    // a folder in no repo has no `repo` row
    if !no_repo {
        x.root = clean(&root);
        let name = crate::panel::project::name;
        x.project = super::fleet::project_at(&x.work).map(|p| name(&p)).filter(|p| *p != name(&root));
    }
    x.branch = super::fleet::branch_at(&x.work).map(|b| clean(&b));
    let sess = review_root().map(|review| session_dir(&review, &x.id, &root)).transpose()?;
    if !root.is_empty() && !no_repo {
        x.base = match head(|a| run_by(&root, &[], None, a, Instant::now() + PROBE_WAIT)) {
            Ok(Head::Commit(_)) => {
                let chosen = sess
                    .as_ref()
                    .and_then(|s| std::fs::read_to_string(s.join("comments.md.base")).ok())
                    .unwrap_or_default();
                review_base(&root, chosen.trim_end_matches('\n'), "", "")
            }
            Ok(Head::Unborn) => BaseRead::Absent,
            // an exit 128, no git, or an answer that is no sha: said, never a base
            Ok(Head::Failed) => BaseRead::Failed,
            // #2367: the read past PROBE_WAIT
            Err(NotRun::Late) => BaseRead::TimedOut(PROBE_WAIT),
            Err(NotRun::WaitFailed(why)) => BaseRead::WaitFailed(why),
        };
    }
    if let Some(sess) = sess.filter(|s| s.is_dir()) {
        let n = (count(&sess.join("comments.md")), count(&sess.join("delivered.md")));
        x.rev_dir = Some((crate::store::shown(&sess), n.0, n.1));
    }
    Ok(x)
}

/// The transcript's doing / said / asked, left out quietly when unreadable, and
/// the open AskUserQuestion's question with its choices, cleaned at its source.
fn doing_rows(path: &std::path::Path) -> (Vec<Doing>, Option<(String, Vec<String>)>) {
    let Some(text) = super::transcript::doing(path) else {
        return (vec![], None);
    };
    let ask = text.lines().find_map(|l| l.strip_prefix("ask\t")).map(|l| {
        let mut f = l.split('\t').map(String::from);
        (f.next().unwrap_or_default(), f.collect())
    });
    let rows = text
        .lines()
        .filter_map(|l| {
            let mut f = l.split('\t');
            let (kind, a) = (f.next()?, clean(f.next()?));
            let age = f.next().and_then(|s| s.parse().ok());
            matches!(kind, "doing" | "said" | "asked").then(|| Doing {
                kind: kind.into(),
                text: a,
                age: if kind == "said" { None } else { age },
            })
        })
        .collect();
    (rows, ask)
}
