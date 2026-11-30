//! The owner's Claude Code accounts, `@cockpit_accounts` (#1601): `name=dir` pairs, each dir a
//! `CLAUDE_CONFIG_DIR`. The board names a pane's account from the dir its hooks recorded, and
//! reads transcripts under each account's `projects` too (`transcript::roots`). Each account's
//! newest status-line reading is kept in the state folder's [`DIR`], and [`closed_for`] says how
//! long it keeps the account closed (#1603).
use std::path::{Path, PathBuf};

thread_local! {
    /// Read once, when the board starts.
    static LISTED: Vec<(String, PathBuf)> = listed();
}

/// [`read`], with an option it cannot read or a value it refuses listing no account, and the log
/// saying why.
fn listed() -> Vec<(String, PathBuf)> {
    read().unwrap_or_else(|e| {
        super::log(&e);
        vec![]
    })
}

/// The option off the server, parsed: the accounts, or why not: a tmux that cannot answer, or a
/// value [`parse`] refuses. `cockpit-tui accounts` says the why itself (#1603).
pub(crate) fn read() -> Result<Vec<(String, PathBuf)>, String> {
    let v = super::tmux(&["show-option", "-gqv", "@cockpit_accounts"]).ok_or("@cockpit_accounts could not be read")?;
    let home = std::env::var("HOME").unwrap_or_default();
    parse(v.trim(), Path::new(&home)).map_err(|e| format!("@cockpit_accounts refused: {e}"))
}

/// `p1=~/.claude p2=/srv/c2`, split on whitespace. A name is ASCII letters, digits, `-` and `_`,
/// listed once. A dir is absolute, `~` or under `~/` (`home`), and on disk: it is resolved,
/// symlinks followed, so a pane's dir matches it however either is spelled, and two names on
/// one dir are refused. Any entry that fails refuses the whole value.
pub(crate) fn parse(s: &str, home: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let mut out: Vec<(String, PathBuf)> = vec![];
    for e in s.split_whitespace() {
        let (name, dir) = e.split_once('=').ok_or_else(|| format!("{e:?} is not name=dir"))?;
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            return Err(format!("{name:?}: a name is letters, digits, - and _"));
        }
        if out.iter().any(|(n, _)| n == name) {
            return Err(format!("{name:?} is listed twice"));
        }
        let elsewhere = || format!("{dir:?}: a dir is absolute, ~ or under ~/");
        let path = match dir.strip_prefix('~') {
            Some(_) if !home.is_absolute() => return Err(format!("{dir:?}: no HOME for ~")),
            Some("") => home.to_path_buf(),
            Some(rest) => home.join(rest.strip_prefix('/').ok_or_else(elsewhere)?),
            None if dir.starts_with('/') => PathBuf::from(dir),
            None => return Err(elsewhere()),
        };
        let path = std::fs::canonicalize(&path).map_err(|err| format!("{dir:?}: {err}"))?;
        if let Some((n, _)) = out.iter().find(|(_, d)| *d == path) {
            return Err(format!("{n:?} and {name:?} are one dir"));
        }
        out.push((name.to_string(), path));
    }
    Ok(out)
}

/// The words that run `claude`, the program, under the account whose config dir is `dir`:
/// `env 'CLAUDE_CONFIG_DIR=<dir>' '<claude>'`, or for `None`, Claude Code's default, `env -u
/// CLAUDE_CONFIG_DIR '<claude>'`: set, Claude Code would look for its global config in that dir
/// and not in home. Each word is quoted, as tmux runs a lone command through the shell. A program
/// that holds `=` is refused: `env` reads such a word before its command as a setting and would
/// run no claude. So is one that starts with `-`, which `env -u` and a script's `#!` interpreter
/// read as an option (#1761). The one rule for `accounts start` (#1724) and a layout restore
/// (#1691).
pub(crate) fn run_under(dir: Option<&str>, claude: &str) -> Result<String, String> {
    use crate::msg::sh_quote;
    if claude.contains('=') {
        return Err(format!("COCKPIT_CLAUDE {claude:?} holds =, which env reads as a setting"));
    }
    if claude.starts_with('-') {
        return Err(format!(
            "COCKPIT_CLAUDE {claude:?} starts with -, which env -u or a script's #! interpreter reads as an option"
        ));
    }
    let cfg = match dir {
        Some(d) => sh_quote(&format!("CLAUDE_CONFIG_DIR={d}")),
        None => "-u CLAUDE_CONFIG_DIR".to_string(),
    };
    Ok(format!("env {cfg} {}", sh_quote(claude)))
}

/// The name of the listed account whose dir is `cfg`, a pane's `@cockpit_cfg`, resolved; an empty
/// `cfg` is Claude Code's default dir. `?` when `unseen`: the pane's hooks ran under Claude Code's
/// env scrub and saw no dir, so the default is not assumed. `None` when no account is listed
/// or none has that dir.
pub(crate) fn name_of(cfg: &str, unseen: bool) -> Option<String> {
    LISTED.with(|l| {
        if l.is_empty() {
            return None;
        }
        if unseen {
            return Some(UNSEEN.to_string());
        }
        let dir = super::account_dir(cfg, std::env::var("HOME").ok().as_deref())?;
        let dir = std::fs::canonicalize(dir).ok()?;
        l.iter().find(|(_, d)| *d == dir).map(|(n, _)| n.clone())
    })
}

/// Each listed account's dir, resolved, in the option's order.
pub(crate) fn dirs() -> Vec<PathBuf> {
    LISTED.with(|l| l.iter().map(|(_, d)| d.clone()).collect())
}

/// The name [`name_of`] gives a pane whose hooks ran under the env scrub. No listed name is
/// this, so no reading is kept under it (#1603).
pub(crate) const UNSEEN: &str = "?";

/// #1603: the state folder's `tmux-cockpit/accounts/`. It holds one file per listed account,
/// named by it: the newest status-line reading of a pane on that account, as `@panestate_rl`
/// holds it, and a newline. The hook's `acct-note` writes it.
pub const DIR: &str = "accounts";

/// #1603: how long past a window's reset its account stays closed, 60 s, for a clock that runs
/// behind the server's.
pub const GRACE: u64 = 60;

/// The most of an account's file [`reading`] reads: a reading is about 40 bytes.
const READ_MAX: u64 = 256;

/// #1603: an account's kept reading as [`reading`] reads it: `None` with no file, and why for a
/// file that cannot be read.
pub(crate) type Kept = Result<Option<String>, String>;

/// #1603: the newest reading kept for `name` under `root`, the state folder's `tmux-cockpit/`,
/// without its newline: `None` with no file, and why for a file that cannot be read.
pub fn reading(root: &Path, name: &str) -> Kept {
    use std::io::Read;
    let path = root.join(DIR).join(name);
    let mut s = String::new();
    match std::fs::File::open(&path).and_then(|f| f.take(READ_MAX).read_to_string(&mut s)) {
        Ok(_) => Ok(Some(s.trim_end_matches('\n').to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// #1603: how long the account whose newest reading is `reading` stays closed at `now`, in
/// seconds: up to the latest reset of a window it read at 100%, plus [`GRACE`]. `None` when no
/// such window is still ahead. The reading is parsed as the board parses it, at `now` less the
/// grace, so a window inside its grace is still read. A share is rounded up
/// (scripts/agent-context), so 100% is anything over 99%.
pub fn closed_for(reading: &str, now: u64) -> Option<u64> {
    let a = super::Allowance::parse(reading, now.saturating_sub(GRACE), super::Lines::NONE)?;
    [a.five, a.week]
        .into_iter()
        .flatten()
        .filter(|w| w.used == 100)
        .map(|w| w.left)
        .max()
}

#[cfg(test)]
mod tests {
    use super::{DIR, closed_for, parse, reading, run_under};

    /// One rule for running claude under an account (#1724, #1691): the dir set, or Claude Code's
    /// default with the variable unset, the program quoted.
    #[test]
    fn run_under_sets_or_unsets_the_accounts_dir() {
        assert_eq!(
            run_under(Some("/h/.claude-2's"), "/o p/claude").as_deref(),
            Ok(r#"env 'CLAUDE_CONFIG_DIR=/h/.claude-2'\''s' '/o p/claude'"#)
        );
        assert_eq!(run_under(None, "claude").as_deref(), Ok("env -u CLAUDE_CONFIG_DIR 'claude'"));
        // env reads a word with `=` before its command as a setting, and would run no claude
        assert_eq!(
            run_under(None, "/o=p/claude"),
            Err("COCKPIT_CLAUDE \"/o=p/claude\" holds =, which env reads as a setting".into())
        );
        // env -u, and a script's interpreter, read one that starts with `-` as an option
        assert_eq!(
            run_under(None, "-zz/claude"),
            Err("COCKPIT_CLAUDE \"-zz/claude\" starts with -, which env -u or a script's #! interpreter reads as an option".into())
        );
    }
    use std::path::{Path, PathBuf};

    /// A home with `.claude`, `.claude-2` and a link `c2` to the second, removed on drop.
    struct Home(PathBuf);
    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn home(tag: &str) -> Home {
        let h = std::env::temp_dir().join(format!("cockpit-accounts-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&h);
        std::fs::create_dir_all(h.join(".claude")).unwrap();
        std::fs::create_dir_all(h.join(".claude-2")).unwrap();
        std::os::unix::fs::symlink(h.join(".claude-2"), h.join("c2")).unwrap();
        Home(std::fs::canonicalize(&h).unwrap())
    }
    fn names(v: &[(String, PathBuf)]) -> Vec<(&str, &Path)> {
        v.iter().map(|(n, d)| (n.as_str(), d.as_path())).collect()
    }

    #[test]
    fn a_list_reads_tilde_and_absolute_dirs_resolved() {
        let h = home("ok");
        let abs = format!("p2={}/c2/", h.0.display());
        let v = parse(&format!("p1=~/.claude  {abs}\twork=~"), &h.0).unwrap();
        let want = [("p1", h.0.join(".claude")), ("p2", h.0.join(".claude-2")), ("work", h.0.clone())];
        assert_eq!(names(&v), want.iter().map(|(n, d)| (*n, d.as_path())).collect::<Vec<_>>());
        assert!(parse("", &h.0).unwrap().is_empty(), "unset lists none");
    }

    #[test]
    fn any_bad_entry_refuses_the_whole_list() {
        let h = home("bad");
        let bad = [
            ("p1=~/.claude p2", "not name=dir"),
            ("p1=~/.claude =~/.claude-2", "a name is"),
            ("p.1=~/.claude", "a name is"),
            ("p1=~/.claude p1=~/.claude-2", "listed twice"),
            ("p1=.claude", "a dir is absolute"),
            ("p1=~x/.claude", "a dir is absolute"),
            ("p1=~/.claude-9", "No such file"),
            ("p1=~/.claude-2 p2=~/c2", "are one dir"),
        ];
        for (s, why) in bad {
            let e = parse(s, &h.0).expect_err(s);
            assert!(e.contains(why), "{s}: {e}");
        }
        assert!(parse("p1=~/.claude", Path::new("")).unwrap_err().contains("no HOME"));
    }

    const T: u64 = 1_793_700_000;

    /// #1603: a reading stamped a minute before T, its 5h window `u5` used with its reset at
    /// `r5`, the weekly one 30 used with its reset a day after T.
    fn at(u5: u8, r5: u64) -> String {
        format!("{}_{u5}_{r5}_30_{}", T - 60, T + 86400)
    }

    #[test]
    fn an_account_is_closed_until_its_full_window_resets_and_the_grace() {
        assert_eq!(closed_for(&at(100, T + 600), T), Some(660));
        assert_eq!(closed_for(&at(100, T - 30), T), Some(30), "inside the grace");
        assert_eq!(closed_for(&at(100, T - 60), T), None, "the grace is over");
        assert_eq!(closed_for(&at(99, T + 600), T), None, "99% is open");
    }

    #[test]
    fn a_reading_is_read_whole_and_a_failed_read_says_why() {
        let h = home("reading");
        std::fs::create_dir_all(h.0.join(DIR).join("dir")).unwrap();
        std::fs::write(h.0.join(DIR).join("p1"), "1_2_3_-_-\n").unwrap();
        assert_eq!(reading(&h.0, "p1"), Ok(Some("1_2_3_-_-".to_string())));
        assert_eq!(reading(&h.0, "p2"), Ok(None), "no file");
        let e = reading(&h.0, "dir").unwrap_err();
        assert!(e.contains("accounts/dir: "), "{e}");
    }

    #[test]
    fn two_full_windows_close_it_until_the_later_reset() {
        let r = format!("{}_100_{}_100_{}", T - 60, T + 600, T + 86400);
        assert_eq!(closed_for(&r, T), Some(86460));
    }
}
