//! An account's plan limit as the account mod saw it answered (#3089): the file `<name>.closed`
//! beside the account's reading: the unix second it opens again, then the organization and the email
//! of the login it was met on, a line each. A pane the mod bills files no reading, so its account's
//! limit is known here alone. An account's name holds no dot, so no reading has that name. Nothing
//! removes the file: it closes nothing once its second has passed or its folder has another login,
//! and the next limit writes it again.
use super::{Login, Whose, whose};
use std::path::{Path, PathBuf};

/// How long a limit whose answer named no time closes the account: an hour. One that still holds
/// then costs a turn on the account, whose answer closes it for the next hour.
const UNKNOWN: u64 = 3600;

/// The most seconds a limit closes an account: 8 days, as a plan's longest window is a week.
const MOST: u64 = 8 * 86400;

fn path(root: &Path, name: &str) -> PathBuf {
    root.join(super::DIR).join(format!("{name}.closed"))
}

/// How long the mod's `word`, an answer's `retry-after`, closes an account, in seconds. Only digits
/// that give 1 to [`MOST`] are a time. Any other word is [`UNKNOWN`]'s.
pub fn span(word: &str) -> u64 {
    let digits = word.bytes().all(|b| b.is_ascii_digit());
    word.parse().ok().filter(|s| digits && (1..=MOST).contains(s)).unwrap_or(UNKNOWN)
}

/// `name` closed for `secs` from `now`, for as long as its folder holds `login`, written as the store
/// writes a file, in the private `accounts/` under `root`, the state folder's `tmux-cockpit/`. `org`
/// is the organization the answer named, the one of the token it came for: a limit of another
/// organization than the login's is another account's ([`whose`]), and is refused. So is a login with no
/// organization, which a later one cannot be told from.
pub(crate) fn write(root: &Path, name: &str, now: u64, secs: u64, login: Option<Login>, org: Option<&str>) -> Result<(), String> {
    let Some(Login { email, org: Some(own) }) = login else {
        return Err(format!(
            "{name}'s folder names no login with an organization, so its limit is not kept"
        ));
    };
    if whose(Some(&own), org) == Whose::Other {
        return Err(format!(
            "{name}'s token belongs to another organization than the login in its folder, so its limit closes nothing"
        ));
    }
    let dir = root.join(super::DIR);
    crate::store::own_leaf(&dir, crate::store::euid())?;
    let tmp = dir.join(format!(".{name}.closed.{}", std::process::id()));
    let text = format!("{}\n{own}\n{email}\n", now + secs);
    crate::store::replace_file(&dir, &tmp, &path(root, name), text.as_bytes())
        .map_err(|(p, e)| format!("cannot write {}: {e}", crate::store::shown(&p)))
}

/// How long the limit kept for `name` still closes it at `now`, in seconds, while `login`, asked
/// only when a time is still ahead, is the login it was written for ([`Login::same`]). A time
/// further ahead than [`MOST`] was written before the clock was set back, and closes nothing. Nor
/// does a file or a login that cannot be read, which is logged, or an `accounts/` folder the store
/// refuses, which [`reading`](super::reading) says.
pub(crate) fn left(root: &Path, name: &str, now: u64, login: impl FnOnce() -> Result<Option<Login>, String>) -> Option<u64> {
    if !matches!(crate::store::present_dir(&root.join(super::DIR), crate::store::euid()), Ok(true)) {
        return None;
    }
    let path = path(root, name);
    let open = |e: String| {
        crate::data::log(&format!("accounts: no limit read from {}: {e}", crate::store::shown(&path)));
        None
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => return open(e.to_string()),
    };
    let mut lines = text.strip_suffix('\n').unwrap_or(&text).splitn(3, '\n');
    let (Some(Ok(until)), Some(org), Some(email)) = (lines.next().map(str::parse::<u64>), lines.next(), lines.next()) else {
        return open("it holds no time and login".into());
    };
    let secs = until.checked_sub(now).filter(|s| (1..=MOST).contains(s))?;
    let was = Login {
        email: email.into(),
        org: Some(org.into()),
    };
    match login() {
        Ok(l) => l.is_some_and(|l| l.same(&was)).then_some(secs),
        Err(e) => open(e),
    }
}
