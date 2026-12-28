//! An account's plan limit as the account mod saw it answered (#3089): the file `<name>.closed`
//! beside the account's reading, the unix second it opens again on one line. A pane the mod bills
//! files no reading, so its account's limit is known here alone. An account's name holds no dot, so
//! no reading has that name. Nothing removes the file: it closes nothing once its second has passed,
//! and the next limit writes it again.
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

/// `name` closed for `secs` from `now`, written as the store writes a file, in the private
/// `accounts/` under `root`, the state folder's `tmux-cockpit/`.
pub fn write(root: &Path, name: &str, now: u64, secs: u64) -> Result<(), String> {
    let dir = root.join(super::DIR);
    crate::store::own_leaf(&dir, crate::store::euid())?;
    let tmp = dir.join(format!(".{name}.closed.{}", std::process::id()));
    let text = format!("{}\n", now + secs);
    crate::store::replace_file(&dir, &tmp, &path(root, name), text.as_bytes())
        .map_err(|(p, e)| format!("cannot write {}: {e}", crate::store::shown(&p)))
}

/// How long the limit kept for `name` still closes it at `now`, in seconds. One further ahead than
/// [`MOST`] was written before the clock was set back, and closes nothing. Nor does a file that
/// cannot be read or holds no time, which is logged.
pub fn left(root: &Path, name: &str, now: u64) -> Option<u64> {
    let path = path(root, name);
    let read = match std::fs::read_to_string(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        r => r.map_err(|e| e.to_string()),
    };
    match read.and_then(|t| t.trim_end().parse::<u64>().map_err(|e| e.to_string())) {
        Ok(until) => until.checked_sub(now).filter(|s| (1..=MOST).contains(s)),
        Err(e) => {
            crate::data::log(&format!("accounts: no limit read from {}: {e}", crate::store::shown(&path)));
            None
        }
    }
}
