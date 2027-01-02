//! What GitHub says about the pull requests and issues on the board (#3439): the state of each, the issues that an open one
//! closes, and the pull request of a branch that no status line named. Only a board asks, off its drawing and its fetch, with
//! the user's `gh`: one call for all boards of the computer, at most every [`EVERY`] seconds. The answer stands in one file of
//! the cache folder that only the board reads. No pane option, no hook and no `--json` has any of it, so no agent hears of it.
use super::pull::{self, Place, Pull};
use super::{Pane, fleet};
use crate::panel::capture;
use crate::panel::changes::{GH_BUDGET, Gh, github_repo, is_hex, origin, owner_repo};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The seconds between two calls, a failed one counted too.
const EVERY: u64 = 120;
/// The seconds that what git says of a folder's branch stands.
const LOCAL_FOR: u64 = 30;
/// The seconds that an answer is kept for, while nobody asks for it again.
const KEEP: u64 = 7 * 86_400;
/// The most numbers and the most branches in one call.
const MOST: usize = 100;
/// The pull requests asked for a branch. One with more of them is not told apart.
const PULLS: usize = 20;
/// The most of the file that is read.
const FILE_MAX: u64 = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum State {
    /// A draft too
    Open,
    Merged,
    Closed,
}

impl State {
    pub fn word(self) -> &'static str {
        match self {
            State::Open => "open",
            State::Merged => "merged",
            State::Closed => "closed",
        }
    }
}

/// Why there is no new answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Why {
    NoGh,
    NoLogin,
    NotReached,
    /// The time of the call can't be kept, so none is made
    NoFile,
}

impl Why {
    pub fn words(self) -> &'static str {
        match self {
            Why::NoGh => "not asked, gh is not installed",
            Why::NoLogin => "not asked, gh is not logged in",
            Why::NotReached => "not reached",
            Why::NoFile => "not asked, as the cache folder can't be written",
        }
    }
}

/// A pull request or an issue as the board shows it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Known {
    pub state: State,
    /// The issues it closes, as `#12`, or `owner/repo#12` in another repo. Only an open pull request has any
    pub closes: Vec<String>,
    /// When GitHub said so
    pub at: u64,
}

/// What GitHub knows for one pane.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Told {
    /// Its branch's pull request, by a status line or by GitHub
    pub pull: Option<(Pull, Option<Known>)>,
    /// What its own numbers are, each by the word its claude gave
    pub own: Vec<(String, Known)>,
    /// Why there is no new answer, so that the ones here have an age
    pub silent: Option<Why>,
}

/// A number's answer, and for a pull request the name and the commit of its head.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Item {
    known: Known,
    head: Option<(String, String)>,
}

/// The file. A number's key is `owner/repo#12` and a branch's `owner/repo branch`, the repo in small letters, as GitHub ignores
/// the case.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
struct Kept {
    /// The second of the last call, written before it
    asked: u64,
    /// The second of the last answer
    answered: u64,
    why: Option<Why>,
    items: BTreeMap<String, Item>,
    /// The pull requests whose head is that branch of that repo itself, and when GitHub said so
    branches: BTreeMap<String, (u64, Vec<u64>)>,
    /// The repos that are forks: a bare number in one can be one of the main repo
    forks: BTreeSet<String>,
}

fn key(repo: &str, n: impl std::fmt::Display) -> String {
    format!("{}#{n}", repo.to_ascii_lowercase())
}

fn branch_key(repo: &str, branch: &str) -> String {
    format!("{} {branch}", repo.to_ascii_lowercase())
}

/// What git says of a branch in a folder.
#[derive(Clone, Debug, Default)]
struct Local {
    /// The repo of the remote `origin` on github.com, if the branch was pushed there
    repo: Option<String>,
    /// The commit it has now
    now: String,
    /// The one it had on GitHub last. With `tracks` only while the branch has nothing on top of it
    last: Option<String>,
    /// Its upstream is the branch of its name on `origin`
    tracks: bool,
    /// Its name there
    there: String,
    at: u64,
}

impl Local {
    /// The branch `branch` of the repo in `root`. Runs nothing that the repo configures.
    fn of(root: &str, branch: &str, at: u64) -> Local {
        let refs = |format: &str, args: &[&str]| {
            let git = capture::spawn_git(root, &[], &[&["for-each-ref", "--format", format], args].concat());
            capture::wait(git, Instant::now() + Duration::from_secs(1)).ok().unwrap_or_default()
        };
        let (here, far) = (format!("refs/heads/{branch}"), format!("refs/remotes/origin/{branch}"));
        let main = "refs/remotes/origin/HEAD";
        let said = refs("%(refname) %(objectname) %(upstream) %(symref)", &[&here, &far, main]);
        let row = |of: &str| {
            let row = said.lines().filter_map(|r| r.strip_prefix(of)?.strip_prefix(' ')).next()?;
            <[&str; 3]>::try_from(row.split(' ').collect::<Vec<_>>()).ok()
        };
        let Some([now, upstream, _]) = row(&here) else {
            return Local { at, ..Local::default() };
        };
        let tracks = upstream == far;
        let last = row(&far).map(|[last, ..]| last).filter(|last| {
            if tracks {
                // with commits on top it is new work, or the branch was set to another commit
                return !refs("%(refname)", &["--merged", last, &here]).is_empty();
            }
            // a ref of this name can be left from an older branch, or be another person's. It can be this branch's own when the
            // branch has its commit and the default branch hasn't. With no known default branch nobody can tell
            let has = refs("%(refname)", &["--contains", last, &here, main]);
            row(main).is_some_and(|[_, _, default]| upstream.is_empty() || upstream == default) && has.lines().eq([here.as_str()])
        });
        Local {
            repo: (tracks || last.is_some())
                .then(|| origin(root))
                .flatten()
                .and_then(|u| github_repo(&u)),
            now: now.into(),
            last: last.map(Into::into),
            tracks,
            there: upstream.strip_prefix("refs/remotes/origin/").unwrap_or(branch).into(),
            at,
        }
    }

    /// Whether `item`, which a status line named, can be the pull request of this branch now: an open one, or one that ended
    /// at the commit the branch has. An ended one of a name that is used again has another commit.
    fn fits(&self, item: &Item) -> bool {
        let commit = item.head.as_ref().map(|(_, c)| c);
        item.known.state == State::Open || commit == Some(&self.now) || (self.tracks && self.at_last(item))
    }

    /// The same for one that only the branch's name leads to. Without the upstream just an open one counts, at the commit of
    /// the ref here, as somebody else can have a new branch of that name.
    fn fits_name(&self, item: &Item) -> bool {
        if self.tracks {
            self.fits(item)
        } else {
            item.known.state == State::Open && self.at_last(item)
        }
    }

    fn at_last(&self, item: &Item) -> bool {
        item.head.as_ref().is_some_and(|(_, c)| self.last.as_ref() == Some(c))
    }
}

impl Kept {
    fn read(path: &Path) -> Option<Kept> {
        let (f, m) = crate::store::open_unfollowed(path).ok()?;
        (m.is_file() && m.len() <= FILE_MAX).then(|| serde_json::from_reader(std::io::BufReader::new(f)).ok())?
    }

    fn write(&self, dir: &Path) -> Result<(), String> {
        let tmp = dir.join(format!("state.json.{}", std::process::id()));
        let text = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        crate::store::replace_file(dir, &tmp, &dir.join("state.json"), &text).map_err(|(p, e)| format!("{}: {e}", p.display()))
    }

    /// Why there is no answer to the last call. A board that ended during it left none, which counts once the last answer
    /// is old.
    fn silent(&self, now: u64) -> Option<Why> {
        let ended = self.asked > self.answered && now > self.asked + 2 * GH_BUDGET.as_secs();
        let late = ended && now > self.answered + 2 * EVERY;
        self.why.or(late.then_some(Why::NotReached))
    }

    fn due(&self, now: u64) -> bool {
        now.abs_diff(self.asked) >= EVERY
    }

    /// The one pull request of `branch` that GitHub names: the open one, else the one that ended at the commit it has. None
    /// when two fit.
    fn by_name(&self, l: &Local, branch: &str) -> Option<(Pull, &Item)> {
        let repo = l.repo.as_deref()?;
        let (_, all) = self.branches.get(&branch_key(repo, branch))?;
        let all: Vec<_> = all.iter().filter_map(|n| Some((*n, self.items.get(&key(repo, n))?))).collect();
        let open = |i: &Item| i.known.state == State::Open;
        let any = all.iter().any(|(_, i)| open(i));
        let mut fit = all.into_iter().filter(|(_, i)| open(i) == any && l.fits_name(i));
        let (n, item) = fit.next()?;
        fit.next().is_none().then(|| (Pull::on_github(repo, n), item))
    }

    /// What `p`, one of `ps`, shows. `l` is its branch's [`Local`], once git said it.
    fn tell(&self, p: &Pane, ps: &[Pane], l: Option<&Local>, silent: Option<Why>) -> Told {
        let branch = fleet::branch(&p.loc);
        let line = said(p, ps).and_then(|pull| {
            let item = pull.github().and_then(|(r, n)| self.items.get(&key(r, n)));
            // a line right after a switch can name the pull request of the branch before
            let of_it = |i: &Item| {
                let l = l?;
                let (head, _) = i.head.as_ref()?;
                Some((head == branch || *head == l.there) && l.fits(i))
            };
            item.is_none_or(|i| of_it(i).unwrap_or(i.known.state == State::Open))
                .then(|| (pull.clone(), item))
        });
        let name = l.and_then(|l| self.by_name(l, branch));
        let open = |i: &Item| i.known.state == State::Open;
        let pull = match (line, name) {
            // an open one wins
            (Some((_, Some(a))), Some((pull, b))) if !open(a) && open(b) => Some((pull, Some(b))),
            (Some(line), _) => Some(line),
            (None, name) => name.map(|(p, i)| (p, Some(i))),
        };
        let own = p.numbers.iter().flat_map(|n| n.repos()).filter_map(|(word, repo, n)| {
            let guess = !word.contains('#') && self.forks.contains(&repo.to_ascii_lowercase());
            let item = self.items.get(&key(&repo, n)).filter(|_| !guess)?;
            Some((word, item.known.clone()))
        });
        Told {
            pull: pull.map(|(p, i)| (p, i.map(|i| i.known.clone()))),
            own: own.collect(),
            silent,
        }
    }
}

/// The pull request that the status lines in the folder of `p`, one of `ps`, name for its branch.
fn said<'a>(p: &Pane, ps: &'a [Pane]) -> Option<&'a Pull> {
    let place = Place::new(&p.root, fleet::branch(&p.loc))?;
    pull::of(&place, ps.iter().filter_map(|o| o.pr.as_ref()))
}

/// What the board asks for.
#[derive(Clone, Debug, Default)]
struct Want {
    /// Each folder that is a repo, and its branch
    places: BTreeSet<(String, String)>,
    /// Each number that a pane has, by its key's parts
    numbers: BTreeSet<(String, u64)>,
    /// Git has not said yet which branch a pane is on, so the one call of two minutes would go without it
    early: bool,
}

/// The board's one memory of it.
#[derive(Default)]
struct Desk {
    want: Want,
    kept: Kept,
    /// The file `kept` was read from
    file: Option<(u64, i64, i64)>,
    local: HashMap<(String, String), Local>,
    /// The file can't be written
    stuck: bool,
    busy: bool,
}

static DESK: LazyLock<Mutex<Desk>> = LazyLock::new(Mutex::default);

fn desk() -> MutexGuard<'static, Desk> {
    DESK.lock().unwrap_or_else(|e| e.into_inner())
}

/// The folder with the file; None with no cache folder.
fn folder() -> Option<PathBuf> {
    let var = |k| std::env::var(k).ok();
    let cache = crate::store::xdg_dir(var("XDG_CACHE_HOME").as_deref(), var("HOME").as_deref(), ".cache")?;
    Some(cache.join("tmux-cockpit/github"))
}

/// Whether the value of `@cockpit_board_github` has GitHub asked.
pub fn on(value: &str) -> bool {
    value != "off"
}

/// Gives each of `ps` what is known for it, and keeps what to ask next. Without `ask` nothing of GitHub is shown, and
/// [`start`] asks nothing. Reads one small file and starts no program.
pub fn fill(ps: &mut [Pane], ask: bool) {
    let mut d = desk();
    d.want = Want::default();
    if ask {
        for p in ps.iter() {
            let branch = fleet::branch(&p.loc);
            if !p.root.is_empty() && !branch.is_empty() {
                d.want.places.insert((p.root.clone(), branch.into()));
            }
            d.want.early |= p.loc.is_empty() && p.pm == fleet::GIT_SLOW;
            let own = p.numbers.iter().flat_map(|n| n.repos());
            let own = own.map(|(_, repo, n)| (repo, n));
            let pulls = said(p, ps).and_then(Pull::github).map(|(r, n)| (r.to_string(), n));
            d.want.numbers.extend(own.chain(pulls));
        }
        let path = folder().map(|f| f.join("state.json"));
        let file = path.as_ref().and_then(|p| std::fs::symlink_metadata(p).ok());
        let file = file.map(|m| (m.ino(), m.mtime(), m.mtime_nsec()));
        if d.file != file {
            d.kept = path.and_then(|p| Kept::read(&p)).unwrap_or_default();
            d.file = file;
        }
    }
    let none = Kept::default();
    let kept = if ask { &d.kept } else { &none };
    let silent = kept
        .silent(super::sessions::now())
        .or(d.stuck.then_some(Why::NoFile))
        .filter(|_| ask);
    let told: Vec<Told> = ps
        .iter()
        .map(|p| {
            let place = (p.root.clone(), fleet::branch(&p.loc).to_string());
            kept.tell(p, ps, d.local.get(&place).filter(|_| ask), silent)
        })
        .collect();
    for (p, t) in ps.iter_mut().zip(told) {
        p.github = t;
    }
}

/// Asks git about the branches and GitHub about all of it, on a thread of its own, when either is due. The board calls it once
/// its rows are handed over.
pub fn start() {
    let mut d = desk();
    let now = super::sessions::now();
    let old = |l: Option<&Local>| l.is_none_or(|l| now.abs_diff(l.at) >= LOCAL_FOR);
    let places: Vec<_> = d.want.places.iter().filter(|p| old(d.local.get(*p))).cloned().collect();
    let some = !d.want.numbers.is_empty() || d.local.values().any(|l| l.repo.is_some());
    if d.busy || d.want.early || (places.is_empty() && !(some && d.kept.due(now))) {
        return;
    }
    d.busy = true;
    let want = d.want.clone();
    d.local.retain(|p, _| want.places.contains(p));
    drop(d);
    std::thread::spawn(move || {
        for (root, branch) in places {
            let l = Local::of(&root, &branch, now);
            desk().local.insert((root, branch), l);
        }
        let d = desk();
        let branches = want
            .places
            .iter()
            .filter_map(|p| Some((d.local.get(p)?.repo.clone()?, p.1.clone())));
        let branches = branches.collect();
        drop(d);
        let done = folder().map(|f| ask(&Gh::from_env(), &f, &want.numbers, &branches, super::sessions::now()));
        let mut d = desk();
        if let Some(Err(why)) = done.as_ref().filter(|_| !d.stuck) {
            super::log(&format!("GitHub is not asked: {why}"));
        }
        d.stuck = !matches!(done, Some(Ok(())));
        d.busy = false;
    });
}

/// Asks GitHub for `numbers` and `branches`, unless a board of this computer did in the last [`EVERY`] seconds, and keeps the
/// answer in `dir`. The time is written before the call, and an error is that it can't be.
fn ask(gh: &Gh, dir: &Path, numbers: &BTreeSet<(String, u64)>, branches: &BTreeSet<(String, String)>, now: u64) -> Result<(), String> {
    if numbers.is_empty() && branches.is_empty() {
        return Ok(());
    }
    crate::store::own_leaf(dir, crate::store::euid())?;
    let file = dir.join("state.json");
    let locked = || {
        let lock = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("lock"));
        lock.and_then(|f| crate::store::hold(f, libc::LOCK_EX, Duration::from_secs(1)))
            .map_err(|e| format!("{}: {e}", dir.join("lock").display()))
    };
    let held = locked()?;
    let mut kept = Kept::read(&file).unwrap_or_default();
    if !kept.due(now) {
        return Ok(());
    }
    kept.asked = now;
    kept.write(dir)?;
    drop(held);
    // what waited longest for an answer goes first, so more than one call's worth takes turns
    let mut numbers: Vec<_> = numbers.iter().cloned().collect();
    numbers.sort_by_key(|(r, n)| kept.items.get(&key(r, n)).map_or(0, |i| i.known.at));
    numbers.truncate(MOST);
    let mut branches: Vec<_> = branches.iter().cloned().collect();
    branches.sort_by_key(|(r, b)| kept.branches.get(&branch_key(r, b)).map_or(0, |b| b.0));
    branches.truncate(MOST);
    let asked = Asked::new(&numbers, &branches);
    let said = call(gh, &asked);
    let _held = locked()?;
    let mut kept = Kept::read(&file).unwrap_or_default();
    match said {
        Ok(data) => {
            asked.take(&data, &mut kept, now);
            (kept.answered, kept.why) = (now, None);
        }
        Err(why) => kept.why = Some(why),
    }
    kept.items.retain(|_, i| now.saturating_sub(i.known.at) < KEEP);
    kept.branches.retain(|_, b| now.saturating_sub(b.0) < KEEP);
    kept.write(dir)
}

/// The fields of a pull request that are asked. No title and no text.
const FIELDS: &str = "fragment P on PullRequest{number state isCrossRepository headRefName headRefOid \
    closingIssuesReferences(first:3){nodes{number repository{nameWithOwner}}}}";

/// One call: what each name in it stands for.
struct Asked<'a> {
    repos: BTreeMap<String, (Vec<u64>, Vec<&'a str>)>,
}

impl<'a> Asked<'a> {
    fn new(numbers: &[(String, u64)], branches: &'a [(String, String)]) -> Asked<'a> {
        let mut repos: BTreeMap<String, (Vec<u64>, Vec<&str>)> = BTreeMap::new();
        for (r, n) in numbers {
            let all = &mut repos.entry(r.to_ascii_lowercase()).or_default().0;
            if !all.contains(n) {
                all.push(*n);
            }
        }
        for (r, b) in branches {
            repos.entry(r.to_ascii_lowercase()).or_default().1.push(b);
        }
        Asked { repos }
    }

    /// The query, and its variables. The repos passed [`owner_repo`], and a branch's name goes as a variable.
    fn query(&self) -> (String, Vec<String>) {
        let (mut body, mut vars) = (String::new(), vec![]);
        for (r, (repo, (numbers, branches))) in self.repos.iter().enumerate() {
            let Some((owner, name)) = repo.split_once('/') else { continue };
            body += &format!("r{r}:repository(owner:\"{owner}\",name:\"{name}\"){{isFork");
            for n in numbers {
                body += &format!(" i{n}:issueOrPullRequest(number:{n}){{...P ...on Issue{{number state}}}}");
            }
            for (b, branch) in branches.iter().enumerate() {
                let v = vars.len();
                for (sort, states) in [("o", "OPEN"), ("e", "[MERGED,CLOSED]")] {
                    body +=
                        &format!(" {sort}{b}:pullRequests(headRefName:$b{v},states:{states},first:{PULLS}){{totalCount nodes{{...P}}}}");
                }
                vars.push(format!("b{v}={branch}"));
            }
            body += "}";
        }
        let head: String = (0..vars.len()).map(|v| format!("$b{v}:String!,")).collect();
        let head = if head.is_empty() { head } else { format!("({head})") };
        (format!("query{head}{{{body}}} {FIELDS}"), vars)
    }

    /// Puts what `data` says into `kept`. The reply is outside text: each field is checked, and what fails is not known.
    fn take(&self, data: &Value, kept: &mut Kept, now: u64) {
        for (r, (repo, (numbers, branches))) in self.repos.iter().enumerate() {
            let said = &data[format!("r{r}")];
            if said["isFork"] == true {
                kept.forks.insert(repo.clone());
            } else {
                kept.forks.remove(repo);
            }
            for n in numbers {
                match item(&said[format!("i{n}")], repo, now) {
                    Some((m, i)) if m == *n => kept.items.insert(key(repo, n), i),
                    _ => kept.items.remove(&key(repo, n)),
                };
            }
            for (b, branch) in branches.iter().enumerate() {
                let mut own = vec![];
                // the ended ones count only with no open one
                let all = ["o", "e"].map(|sort| pulls(&said[format!("{sort}{b}")], repo, branch, now));
                let all = match all {
                    [Some(open), _] if !open.is_empty() => open,
                    [Some(_), Some(ended)] => ended,
                    _ => vec![],
                };
                for (n, i) in all {
                    own.push(n);
                    kept.items.insert(key(repo, n), i);
                }
                kept.branches.insert(branch_key(repo, branch), (now, own));
            }
        }
    }
}

/// The pull requests in `list` whose head is `branch` in `repo` itself, not in a fork. None when there are more than were asked.
fn pulls(list: &Value, repo: &str, branch: &str, now: u64) -> Option<Vec<(u64, Item)>> {
    let nodes = list["nodes"].as_array()?;
    if list["totalCount"].as_u64()? > nodes.len() as u64 {
        return None;
    }
    let own = nodes.iter().filter(|n| n["isCrossRepository"] == false);
    let own = own.filter_map(|n| item(n, repo, now));
    Some(own.filter(|(_, i)| i.head.as_ref().is_some_and(|(h, _)| h == branch)).collect())
}

/// One pull request or issue of `repo`, and its number.
fn item(v: &Value, repo: &str, now: u64) -> Option<(u64, Item)> {
    let state = match v["state"].as_str()? {
        "OPEN" => State::Open,
        "MERGED" => State::Merged,
        "CLOSED" => State::Closed,
        _ => return None,
    };
    let commit = v["headRefOid"].as_str().filter(|c| c.len() >= 40 && is_hex(c));
    let head = v["headRefName"].as_str().zip(commit).map(|(h, c)| (h.to_string(), c.to_string()));
    let closes = v["closingIssuesReferences"]["nodes"].as_array().filter(|_| state == State::Open);
    let closes = closes.into_iter().flatten().filter_map(|i| {
        let (n, of) = (i["number"].as_u64()?, owner_repo(i["repository"]["nameWithOwner"].as_str()?)?);
        let of = if of.eq_ignore_ascii_case(repo) { String::new() } else { of };
        Some(format!("{of}#{n}"))
    });
    let known = Known {
        state,
        closes: closes.collect(),
        at: now,
    };
    Some((v["number"].as_u64()?, Item { known, head }))
}

/// The `data` of GitHub's reply. One unknown number makes `gh` exit 1, with the others' answers in its output.
fn call(gh: &Gh, asked: &Asked) -> Result<Value, Why> {
    let (query, vars) = asked.query();
    let query = format!("query={query}");
    let mut args = vec!["api", "graphql", "--hostname", "github.com", "-f", &query];
    for v in &vars {
        args.extend(["-f", v]);
    }
    let run = gh.start(&args).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => Why::NoGh,
        _ => Why::NotReached,
    })?;
    let (status, out, _) = capture::ended(run, Instant::now() + gh.budget).map_err(|_| Why::NotReached)?;
    let mut said: Value = serde_json::from_slice(&out).unwrap_or_default();
    match said["data"].take() {
        data if data.is_object() => Ok(data),
        // gh's own exit for no login, and GitHub's word for one that has ended
        _ if status.code() == Some(4) || said["message"] == "Bad credentials" => Err(Why::NoLogin),
        _ => Err(Why::NotReached),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A `gh` that answers `reply` and exits 1, as the real one does for one unknown number, and a folder for the file.
    fn rig(tag: &str, reply: &str) -> (Gh, PathBuf) {
        let dir = std::env::temp_dir().join(format!("cockpit-github-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("reply"), reply).unwrap();
        let gh = dir.join("gh");
        let script = format!("#!/bin/sh\necho \"$*\" >> {0}/calls\ncat {0}/reply\nexit 1\n", dir.display());
        std::fs::write(&gh, script).unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o700)).unwrap();
        let gh = Gh {
            program: gh.into(),
            path: None,
            budget: Duration::from_secs(20),
        };
        (gh, dir)
    }

    fn pr(n: u64, state: &str, fork: bool, commit: &str) -> String {
        format!(
            r#"{{"number":{n},"state":"{state}","isCrossRepository":{fork},"headRefName":"pay","headRefOid":"{commit}",
                "closingIssuesReferences":{{"nodes":[{{"number":3,"repository":{{"nameWithOwner":"Acme/Shop"}}}}]}}}}"#
        )
    }

    /// A repo whose branch `pay` is made by `script`, after one commit on the default branch of `origin`.
    fn repo(tag: &str, script: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cockpit-github-repo-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let start = "set -e; git init -q -b main; git remote add origin https://github.com/acme/shop.git
            c() { git commit -q --allow-empty -m \"$1\"; }; far() { git update-ref refs/remotes/origin/$1 $2; }
            c one; far main main; git symbolic-ref refs/remotes/origin/HEAD refs/remotes/origin/main\n";
        let mut sh = std::process::Command::new("sh");
        for (k, _) in std::env::vars().filter(|(k, _)| k.starts_with("GIT_")) {
            sh.env_remove(k);
        }
        sh.args(["-c", &format!("{start}{script}")]).current_dir(&dir).env("HOME", &dir);
        for who in ["AUTHOR", "COMMITTER"] {
            sh.env(format!("GIT_{who}_NAME"), "t").env(format!("GIT_{who}_EMAIL"), "t@t");
        }
        assert!(sh.status().unwrap().success());
        dir
    }

    /// What the board shows for the branch `pay` of the repo that `script` makes, by GitHub's open and ended pull requests of
    /// that name. In these, `OLD` is the commit of the tag `old`, and `NOW` that of the branch on GitHub.
    fn shows(tag: &str, script: &str, open: &[String], ended: &[String]) -> Option<(String, State, Vec<String>)> {
        let root = repo(tag, script);
        let commit = |name: &str| {
            let git = capture::spawn_git(root.to_str().unwrap(), &[], &["rev-parse", "--verify", "-q", name]);
            let got = capture::wait(git, Instant::now() + Duration::from_secs(20))
                .ok()
                .unwrap_or_default();
            got.trim().to_string()
        };
        let (old, now) = (commit("old"), commit("refs/remotes/origin/pay"));
        let list = |l: &[String]| format!(r#"{{"totalCount":{},"nodes":[{}]}}"#, l.len(), l.join(","));
        let reply = format!(r#"{{"data":{{"r0":{{"isFork":false,"o0":{},"e0":{}}}}}}}"#, list(open), list(ended));
        let (gh, dir) = rig(tag, &reply.replace("OLD", &old).replace("NOW", &now));
        let local = Local::of(root.to_str().unwrap(), "pay", 0);
        let branches = local.repo.iter().map(|r| (r.clone(), "pay".to_string())).collect();
        ask(&gh, &dir.join("kept"), &BTreeSet::new(), &branches, 1000).unwrap();
        let kept = Kept::read(&dir.join("kept/state.json")).unwrap_or_default();
        let got = kept
            .by_name(&local, "pay")
            .map(|(p, i)| (p.name(), i.known.state, i.known.closes.clone()));
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        got
    }

    #[test]
    fn a_branch_never_has_the_pull_request_of_a_fork_or_of_another_branch_with_its_name() {
        let (open, old, now) = (
            pr(9, "OPEN", false, "NOW"),
            pr(5, "MERGED", false, "OLD"),
            pr(7, "MERGED", false, "NOW"),
        );
        let fork = pr(8, "OPEN", true, "NOW");
        let is = |n: &str, state, closes: &[&str]| Some((n.to_string(), state, closes.iter().map(|c| c.to_string()).collect::<Vec<_>>()));
        let pushed = "git switch -q -c pay; c two; git tag old; c three; far pay pay; git branch -q -u origin/pay";
        assert_eq!(
            shows("open", pushed, &[open.clone(), fork.clone()], std::slice::from_ref(&now)),
            is("#9", State::Open, &["#3"])
        );
        assert_eq!(shows("fork", pushed, std::slice::from_ref(&fork), &[]), None);
        assert_eq!(shows("again", pushed, &[], std::slice::from_ref(&old)), None);
        assert_eq!(shows("ended", pushed, &[], &[old, now.clone()]), is("#7", State::Merged, &[]));
        assert_eq!(shows("two", pushed, &[open.clone(), pr(10, "OPEN", false, "NOW")], &[]), None);
        assert_eq!(shows("twice", pushed, &[], &[now.clone(), pr(11, "CLOSED", false, "NOW")]), None);
        // a push without -u has the open one, with a commit on top too, but not another person's new one or an ended one
        let bare = "git switch -q -c pay; c two; far pay pay; c three; git tag old";
        let other = pr(12, "OPEN", false, "OLD");
        assert_eq!(
            shows("bare", bare, std::slice::from_ref(&open), &[]),
            is("#9", State::Open, &["#3"])
        );
        assert_eq!(shows("bare-other", bare, std::slice::from_ref(&other), &[]), None);
        assert_eq!(shows("bare-ended", bare, &[], std::slice::from_ref(&now)), None);
        // a ref of that name that is not this branch's: left from before, squashed or merged, or another person's
        let left = "git switch -q -c pay; c two; far pay pay; git switch -q main;";
        let (squashed, merged) = ("c squash; far main main;", "git merge -q --no-ff -m merge pay; far main main;");
        for (tag, script) in [
            ("squashed", format!("{left} {squashed} git switch -q -C pay; c new")),
            ("merged", format!("{left} {merged} git switch -q -C pay; c new")),
            (
                "other-name",
                format!("{left} far pay-2 main; git switch -q -C pay; c new; git branch -q -u origin/pay-2"),
            ),
        ] {
            assert_eq!(
                shows(tag, &script, std::slice::from_ref(&open), std::slice::from_ref(&now)),
                None,
                "{tag}"
            );
        }
        // the default branch here doesn't show the merge: it went into develop, or origin/HEAD is from before a rename
        let develop = "git switch -q -c develop; git merge -q --no-ff -m merge pay; far develop develop;";
        let renamed = "git switch -q -c trunk; git merge -q --no-ff -m merge pay; far trunk trunk;";
        for (tag, script) in [
            ("develop", format!("{left} {develop} git switch -q -C pay; c new")),
            ("renamed", format!("{left} {renamed} git switch -q -C pay; c new")),
            (
                "reset-develop",
                format!("{left} {develop} git switch -q pay; git branch -q -u origin/pay; git reset -q --hard develop; c new"),
            ),
            (
                "reset",
                format!("{left} {squashed} git switch -q pay; git branch -q -u origin/pay; git reset -q --hard main; c new"),
            ),
        ] {
            assert_eq!(shows(tag, &script, &[], std::slice::from_ref(&now)), None, "{tag}");
        }
        // another person's new one, while the ref here is from before. OLD stands for a commit that is not here
        let script = format!("{left} {develop} git switch -q -C pay; c new; git tag old");
        assert_eq!(shows("develop-other", &script, &[other], &[now]), None);
    }

    #[test]
    fn one_call_is_made_in_two_minutes_and_an_unknown_number_costs_no_other_its_state() {
        let reply = r#"{"data":{"r0":{"isFork":false,"i3":{"number":3,"state":"CLOSED"},"i4":null}},"errors":[{"type":"NOT_FOUND"}]}"#;
        let (gh, dir) = rig("limit", reply);
        let (kept, numbers) = (
            dir.join("kept"),
            BTreeSet::from([("acme/shop".to_string(), 3), ("acme/shop".to_string(), 4)]),
        );
        let calls = || std::fs::read_to_string(dir.join("calls")).unwrap().lines().count();
        let states = || -> Vec<(String, State)> {
            let kept = Kept::read(&kept.join("state.json")).unwrap();
            kept.items.iter().map(|(k, i)| (k.clone(), i.known.state)).collect()
        };
        for now in [1000, 1001, 1119] {
            ask(&gh, &kept, &numbers, &BTreeSet::new(), now).unwrap();
        }
        assert_eq!((calls(), states()), (1, vec![("acme/shop#3".to_string(), State::Closed)]));
        // a call that fails counts too, and leaves what was known
        std::fs::write(dir.join("reply"), "no network").unwrap();
        for now in [1120, 1121] {
            ask(&gh, &kept, &numbers, &BTreeSet::new(), now).unwrap();
        }
        let silent = Kept::read(&kept.join("state.json")).unwrap().silent(1121);
        assert_eq!((calls(), states().len(), silent), (2, 1, Some(Why::NotReached)));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
