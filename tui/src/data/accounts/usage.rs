//! An account's limits asked of its own claude, `claude -p /usage`, which makes no model request
//! (<https://code.claude.com/docs/en/agent-sdk/typescript>, `SDKUsageReport`, an experimental type). The
//! 5-hour and the weekly limit go into the account's reading, the file the status line writes, and the
//! limit of one model into `<name>.model` beside it, since the status line has none and would drop it. An
//! account's name holds no dot, so no reading has that name. Nothing else of the answer is kept or logged.
//! Claude Code can answer with figures up to 60 minutes old, and the report does not say so.
use super::due::{self, Due};
use crate::hook::plan::{self, Edge};
use crate::panel::capture::{ErrOut, bounded, ended_while};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The age, in seconds, past which a reading is asked again and says how old it is.
pub(crate) const FRESH: u64 = 5 * 60;

/// How long an answer may take. Claude Code adds up the folder's old conversations first: 8 s for 4.7 GB.
const WAIT: Duration = Duration::from_secs(60);

/// How long `claude --version` may take.
const VERSION_WAIT: Duration = Duration::from_secs(10);

/// The first Claude Code whose `/usage` has the report.
const SINCE: [f64; 3] = [2.0, 1.0, 273.0];

/// Why an account has no new limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// The report came with no 5-hour and no weekly limit in it, as with no internet.
    NoLimits,
    /// Claude Code is older than [`SINCE`].
    Old,
    /// A login with no plan, such as an API key's: Claude Code makes no report for it.
    NoPlan,
    /// No answer in [`WAIT`], or no version in [`VERSION_WAIT`].
    Late,
    /// Anything else. The log says what.
    Failed,
}

impl Why {
    /// What the account's row says.
    pub(crate) fn words(self) -> &'static str {
        match self {
            Why::NoLimits => "Claude Code gave no limits",
            Why::Old => "Claude Code is too old",
            Why::NoPlan => "this login has no plan limits",
            Why::Late => "no answer in time",
            Why::Failed => "Claude Code could not be asked",
        }
    }

    /// What to do about it, for the line under the list.
    pub(crate) fn todo(self) -> &'static str {
        match self {
            Why::NoLimits => "Check the internet, then press r.",
            Why::Old => "Run claude update, then press r. It needs 2.1.273.",
            Why::NoPlan => "It has no Claude plan, as with an API key.",
            Why::Late => "Press r to ask again.",
            Why::Failed => "Press r to ask again. The log says why.",
        }
    }
}

/// The limit of one model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    pub name: String,
    pub used: u8,
    /// The seconds until it resets. None while nothing of it is used.
    pub left: Option<u64>,
    pub age: u64,
}

fn model_path(root: &Path, name: &str) -> PathBuf {
    root.join(super::DIR).join(format!("{name}.model"))
}

/// What a model's file holds: when it was read, the share, the reset and the model's name. None for an empty one.
fn model_fields(text: &str) -> Option<(u64, u8, Option<u64>, &str)> {
    let mut w = text.trim_end().splitn(4, ' ');
    let (at, used, reset, name) = (w.next()?.parse().ok()?, w.next()?.parse().ok()?, w.next()?, w.next()?);
    let reset = if reset == "-" { None } else { Some(reset.parse().ok()?) };
    Some((at, Some(used).filter(|u| *u <= 100)?, reset, name))
}

/// The model limit kept for `name` at `now`: none past its reset, or for a file that holds none.
pub(crate) fn model(root: &Path, name: &str, now: u64) -> Option<Model> {
    let text = std::fs::read_to_string(model_path(root, name)).ok()?;
    let (at, used, reset, name) = model_fields(&text)?;
    let left = match reset {
        None => None,
        Some(r) => Some(r.checked_sub(now).filter(|s| (1..=crate::data::RESET_MAX).contains(s))?),
    };
    Some(Model {
        name: crate::pick::clean(name),
        used,
        left,
        age: now.saturating_sub(at),
    })
}

/// When `name` was last asked: the time of its model's file, which [`keep`] writes with no model too.
fn asked(root: &Path, name: &str) -> Option<SystemTime> {
    std::fs::metadata(model_path(root, name)).and_then(|m| m.modified()).ok()
}

/// Whether `name`, whose reading is `reading`, is to be asked at `now`: no reading, one older than [`FRESH`], or
/// not asked for so long. The status line renews the reading alone, and the limit of one model comes only from here.
pub(crate) fn stale(root: &Path, name: &str, reading: &super::Kept, now: u64) -> bool {
    let read = reading.as_ref().ok().and_then(|r| crate::data::reading_fields(r.as_deref()?));
    let asked = asked(root, name).and_then(|t| t.duration_since(UNIX_EPOCH).ok());
    let old = |at: Option<u64>| at.is_none_or(|at| now.saturating_sub(at) > FRESH);
    old(read.map(|(at, _)| at)) || old(asked.map(|t| t.as_secs()))
}

/// Whether the claude that [`account`] starts has the report. An older one may read `/usage` as a prompt, which costs.
fn has_report(dir: Option<&Path>, claude: &str, none: &Path, go: impl Fn() -> bool) -> Result<(), Why> {
    let mut c = account(dir, claude, none);
    c.arg("--version");
    let said = run(c, VERSION_WAIT, go)?;
    match crate::data::transcript::version(&String::from_utf8_lossy(&said)) {
        Some(v) if v >= SINCE => Ok(()),
        Some(_) => Err(Why::Old),
        None => failed("claude --version printed no version"),
    }
}

fn failed<T>(why: &str) -> Result<T, Why> {
    crate::data::log(&format!("accounts: limits not read: {why}"));
    Err(Why::Failed)
}

/// What `c` printed, whatever its exit, within `wait` and while `go` holds.
fn run(c: Command, wait: Duration, go: impl Fn() -> bool) -> Result<Vec<u8>, Why> {
    use crate::panel::capture::Unended;
    match bounded(c, ErrOut::Null).map(|g| ended_while(g, Instant::now() + wait, go)) {
        Ok(Ok((_, out, _))) => Ok(out),
        Ok(Err(Unended::Late)) => Err(Why::Late),
        Ok(Err(Unended::WaitFailed(e))) => failed(&e.to_string()),
        Err(e) => failed(&format!("claude could not run, {e}")),
    }
}

/// `claude` for the account whose claude runs under `dir`, in the empty folder `none`. The version check and the
/// question both start it here: `claude` can be a script that picks its version by the folder or the environment.
fn account(dir: Option<&Path>, claude: &str, none: &Path) -> Command {
    let mut c = Command::new(claude);
    super::as_account(&mut c, dir, none);
    c.current_dir(none).env_remove("TMUX").env_remove("TMUX_PANE");
    c
}

/// `/usage` of an [`account`]. Safe mode starts no hook, plugin or MCP server, so the run is no agent of cockpit's.
/// It reads much, so it runs at the lowest priority.
fn command(dir: Option<&Path>, claude: &str, none: &Path) -> Command {
    use std::os::unix::process::CommandExt;
    let mut c = account(dir, claude, none);
    c.args(["-p", "/usage", "--output-format", "stream-json", "--verbose", "--safe-mode"]);
    c.args(["--no-session-persistence", "--tools", ""]);
    // SAFETY: runs between fork and exec, and makes two system calls that take plain integers. One that fails
    // leaves the priority as it is.
    unsafe {
        c.pre_exec(|| {
            const PROCESS: libc::c_int = 1;
            const IDLE: libc::c_int = 3 << 13;
            libc::setpriority(libc::PRIO_PROCESS, 0, 19);
            libc::syscall(libc::SYS_ioprio_set, PROCESS, 0, IDLE);
            Ok(())
        });
    }
    c
}

/// The limits of one report: a share and a reset per window, as [`crate::data::reading_fields`] has them, and the
/// model limit most used.
#[derive(Debug, Default, PartialEq)]
struct Limits {
    windows: [Option<(u8, Option<u64>)>; 2],
    model: Option<(String, u8, Option<u64>)>,
}

/// The limits in what the command printed.
fn limits(out: &[u8]) -> Result<Limits, Why> {
    let text = String::from_utf8_lossy(out);
    let mut rows = text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok());
    let Some(said) = rows.find(|m| m["type"] == "assistant") else {
        return failed("claude -p /usage gave no answer");
    };
    let Some(report) = said.get("usage_report").filter(|r| !r.is_null()) else {
        return Err(Why::NoPlan);
    };
    let Some(rows) = report["rate_limits"]["limits"].as_array() else {
        return Err(Why::NoLimits);
    };
    let mut all = Limits::default();
    for row in rows {
        let Some(used) = row["percent"].as_f64() else { continue };
        let used = used.ceil().clamp(0.0, 100.0) as u8;
        let reset = match row["resets_at"].as_str() {
            None => None,
            Some(at) => match crate::data::transcript::epoch(&at.replace("+00:00", "Z")).and_then(|s| u64::try_from(s).ok()) {
                Some(s) => Some(s),
                None => return failed("a limit's reset is no time"),
            },
        };
        let model = row["scope"]["model"]["display_name"].as_str().filter(|n| !n.is_empty());
        match (row["kind"].as_str(), model) {
            (Some("session"), _) => all.windows[0] = Some((used, reset)),
            (Some("weekly_all"), _) => all.windows[1] = Some((used, reset)),
            (Some("weekly_scoped"), Some(name)) if all.model.as_ref().is_none_or(|m| m.1 < used) => {
                all.model = Some((name.into(), used, reset));
            }
            _ => {}
        }
    }
    match all.windows {
        [None, None] => Err(Why::NoLimits),
        _ => Ok(all),
    }
}

/// Keeps every window from asking account `name` for its limits while it is held.
pub(crate) fn hold_asks(root: &Path, name: &str) -> Result<crate::store::Held, String> {
    let folder = root.join(super::DIR);
    crate::store::own_leaf(&folder, crate::store::euid())?;
    let open = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(folder.join(format!("{name}.ask")));
    let held = open.and_then(|f| crate::store::hold(f, libc::LOCK_EX, Duration::from_millis(50)));
    held.map_err(|e| match e.kind() {
        std::io::ErrorKind::WouldBlock => format!(
            "another window asks {} for its usage right now. Try again in a moment",
            super::shown(name)
        ),
        _ => format!("cannot lock the usage of {}: {e}", super::shown(name)),
    })
}

/// Asks the claude of account `name` for its limits and keeps them under `root`, the state folder's
/// `tmux-cockpit/`. One ask of an account runs at a time: a second one waits, and takes what the first one got.
pub(crate) fn ask(root: &Path, name: &str, dir: Option<&Path>, claude: &str, go: impl Fn() -> bool) -> Result<(), Why> {
    let began = Instant::now();
    let none = super::no_profile_dir(root).or_else(|e| failed(&e))?;
    let folder = root.join(super::DIR);
    crate::store::own_leaf(&folder, crate::store::euid()).or_else(|e| failed(&e))?;
    let lock = folder.join(format!("{name}.ask"));
    let open = || std::fs::OpenOptions::new().create(true).append(true).open(&lock);
    let before = asked(root, name);
    let _held = loop {
        let held = open().and_then(|f| crate::store::hold(f, libc::LOCK_EX, Duration::from_millis(50)));
        match held {
            Ok(h) => break h,
            Err(e) if e.kind() != std::io::ErrorKind::WouldBlock => return failed(&format!("cannot lock {}: {e}", lock.display())),
            Err(_) if !go() || began.elapsed() > WAIT => return Err(Why::Late),
            Err(_) => {}
        }
    };
    if asked(root, name) != before {
        return Ok(());
    }
    // a rename holds the lock too: by now the folder can be gone, and a claude would make it again
    if let Some(why) = dir.and_then(|d| super::renamed(d).or_else(|| (!d.is_dir()).then(|| "its folder is gone".into()))) {
        return failed(&why);
    }
    has_report(dir, claude, &none, &go)?;
    let all = limits(&run(command(dir, claude, &none), WAIT, &go)?)?;
    keep(root, name, &all, crate::data::sessions::now()).or_else(|e| failed(&e))
}

/// Writes `all` as read at `now`, the reading by the status line's own rule ([`plan::note`]). A share falls before its
/// reset only as the account's plan changes. One that is 1 under the kept one is the status line's rounded otherwise, at any
/// age: the kept one stays and counts as read now. One further under it, or a model's under its kept one, which came from here too, shows an old answer
/// while the kept one is not [`plan::OUTLIVED`]: nothing of it is kept, and the row goes on saying how old its reading is. A reading that closes the account leaves the mark by
/// which the next status line starts auto mode. The model's file is written last and each time, as its time says that the
/// ask is done.
fn keep(root: &Path, name: &str, all: &Limits, now: u64) -> Result<(), String> {
    let reset = |r: Option<u64>| r.map_or("-".into(), |r| r.to_string());
    let kept = |n: &str| super::reading(root, n);
    let model_file = format!("{name}.model");
    let held = std::fs::read_to_string(model_path(root, name)).unwrap_or_default();
    let mut old = match (model_fields(&held), &all.model) {
        (Some((at, used, r, was)), Some(new)) => {
            now < at + plan::OUTLIVED && was == new.0 && plan::lower_window(Some((used, r)), Some((new.1, new.2)))
        }
        _ => false,
    };
    let mut windows = all.windows;
    let reading = kept(name).ok().flatten().and_then(|k| crate::data::reading_fields(&k));
    if let Some((at, was)) = reading {
        for (new, was) in windows.iter_mut().zip(was).filter(|(new, was)| plan::lower_window(*was, **new)) {
            match was.zip(*new).is_some_and(|(was, new)| was.0 - new.0 > 1) {
                true => old |= now < at + plan::OUTLIVED,
                false => *new = was,
            }
        }
    }
    if old {
        return replace(root, &model_file, &held);
    }
    let [five, week] = windows.map(|w| w.map_or("-_-".into(), |(used, r)| format!("{used}_{}", reset(r))));
    let reading = format!("{}_{five}_{week}", now / 60 * 60);
    if let Ok(Some(n)) = plan::note("", Some(&reading), now, &|_| Some(Some(name.into())), &kept, &|n| {
        due::read(root, n)
    }) {
        match n.edge {
            Edge::None => {}
            Edge::Drop => {
                due::take(root, name);
            }
            // never tried, so the next status line tries it at once
            Edge::Try(told) => due::write(root, name, Due::new(0, told))?,
        }
        replace(root, name, &format!("{reading}\n"))?;
    }
    let model = all.model.as_ref().map_or(String::new(), |(model, used, r)| {
        format!("{} {used} {} {model}\n", now / 60 * 60, reset(*r))
    });
    replace(root, &model_file, &model)
}

fn replace(root: &Path, file: &str, text: &str) -> Result<(), String> {
    let dir = root.join(super::DIR);
    let tmp = dir.join(format!(".{file}.{}", std::process::id()));
    crate::store::replace_file(&dir, &tmp, &dir.join(file), text.as_bytes())
        .map_err(|(p, e)| format!("cannot write {}: {e}", crate::store::shown(&p)))
}
