//! The owner's Claude Code accounts are its config folders (#1814): `~/.claude`, Claude Code's
//! default, named [`MAIN`], and each `~/.claude-<name>` folder that is one ([`way_in`], #2714),
//! named by its suffix. Whether one is logged in is claude's answer ([`auth_status`]), never a file
//! cockpit looks for (#1846): a login in a folder's `.claude.json` says only that it was used. The
//! board names a pane's account from the dir its hooks recorded, and reads transcripts under each
//! account's `projects` too (`transcript::roots`). The folders are read again at each refresh, so
//! one made while the board runs is listed at its next one. Each account's newest status-line
//! reading is kept in the state folder's [`DIR`], and [`closed_for`] says how long it keeps the
//! account closed (#1603). [`next_folder`] makes a new account's folder for the picker's Add
//! account, [`auth_status`] asks claude whether its login finished, and [`trust`] gives main's
//! trust values to it, to each account `accounts start` opens a window on, and to the account
//! `accounts switch` moves a pane to (#1815, #1816, #1725).
use std::path::{Path, PathBuf};

pub(crate) mod trust;

/// The account of `~/.claude`, Claude Code's default config folder.
pub const MAIN: &str = "main";

/// What every other account's folder in the home folder is named after: `.claude-<name>`.
const PREFIX: &str = ".claude-";

/// What [`find`] found under a home: the accounts, and each `.claude` or `.claude-…` entry it
/// passed over, by its path in the home, with why (#1814).
pub(crate) struct Found {
    pub(crate) accounts: Vec<(String, PathBuf)>,
    pub(crate) skipped: Vec<(PathBuf, String)>,
    /// #2714: why `@cockpit_pool` could not be read, when a folder needed it: a folder only the
    /// pool names is then left out of `accounts`.
    pub(crate) pool_unread: Option<String>,
}

impl Found {
    /// #2714: `why`, a caller's reason that a name is not among the accounts, and when a folder
    /// needed `@cockpit_pool` and it could not be read, that too, as the name may be one only the
    /// pool names.
    pub(crate) fn with_pool_note(&self, why: String) -> String {
        match &self.pool_unread {
            None => why,
            Some(e) => format!("{why} (a folder only @cockpit_pool names is left out, as the pool cannot be read: {e})"),
        }
    }
}

/// [`find`] under `HOME`, with the pool tmux holds ([`tmux_pool`]), or why there is none to look
/// under or it cannot be read.
pub(crate) fn read() -> Result<Found, String> {
    read_with(&tmux_pool)
}

/// [`read`] with `pool` in place of tmux's `@cockpit_pool`.
pub(crate) fn read_with(pool: &dyn Fn() -> Result<String, String>) -> Result<Found, String> {
    let home = home().map_err(|e| format!("no account: {e}"))?;
    find(Path::new(&home), pool)
}

/// #2714: no pool, for [`find`] in a reader that needs only folders that show use: `accounts
/// dirs`, which install.sh --check reads with maybe no tmux, and the same-login check, as a folder
/// only the pool lets in holds no login.
pub(crate) fn no_pool() -> Result<String, String> {
    Ok(String::new())
}

/// #2714: `@cockpit_pool` as tmux holds it, for [`find`]: its names count as accounts.
pub(crate) fn tmux_pool() -> Result<String, String> {
    super::global_option("@cockpit_pool")
}

/// `HOME` as it is spelled, where the accounts' folders are, or why there is none. A `HOME` that
/// is not UTF-8 reads as unset.
pub(crate) fn home() -> Result<String, String> {
    home_from(std::env::var("HOME").ok().as_deref())
}

/// [`home`]'s rule on a `HOME` value given to it: the value as it is spelled when it is an
/// absolute path, or why it is not one (unset, empty or relative).
pub(crate) fn home_from(home: Option<&str>) -> Result<String, String> {
    let home = home.unwrap_or_default();
    if !Path::new(home).is_absolute() {
        return Err("HOME is not an absolute path".into());
    }
    Ok(home.to_owned())
}

/// The highest number [`next_folder`] tries, so a home full of `.claude-<N>` entries ends it.
const LAST: u32 = 999;

/// #1815: a new account's folder, `<home>/.claude-<N>` for the smallest `N` from 2 up that no
/// entry holds, made here with mode 0700, and its `N`. Making a folder fails on any entry already
/// there, so it never takes one it did not make, and two adds at once never share one.
pub(crate) fn next_folder(home: &str) -> Result<(u32, PathBuf), String> {
    use std::os::unix::fs::DirBuilderExt;
    for n in 2..=LAST {
        let d = made_folder(home, n);
        match std::fs::DirBuilder::new().mode(0o700).create(&d) {
            Ok(()) => return Ok((n, d)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("cannot make {}: {e}", crate::store::shown(&d))),
        }
    }
    Err(format!("no free ~/{PREFIX}<N> from 2 to {LAST}"))
}

/// #1815: the folder [`next_folder`] makes for `n` under `home`.
fn made_folder(home: &str, n: u32) -> PathBuf {
    PathBuf::from(format!("{home}/{PREFIX}{n}"))
}

/// #1815: `dir`'s `N` when it is a folder [`next_folder`] makes under `home`: spelled as it spells
/// one, and a folder, not a link. `None` for any other path.
pub(crate) fn made_number(home: &str, dir: &str) -> Option<u32> {
    let n: u32 = dir.strip_prefix(&format!("{home}/{PREFIX}"))?.parse().ok()?;
    let spelled = (2..=LAST).contains(&n) && made_folder(home, n).as_os_str() == dir;
    let folder = Path::new(dir).symlink_metadata().is_ok_and(|m| m.is_dir());
    (spelled && folder).then_some(n)
}

/// #1815: the folder `d` as it is now, the device and inode of its own entry, never a link's
/// target, as `<dev>:<ino>`. `accounts add` hands it to the login window as it makes the folder,
/// and `accounts login` removes a folder only while it still reads the same: the one that add
/// made. Why not, when `d` is no folder.
pub(crate) fn made_mark(d: &Path) -> Result<String, String> {
    use std::os::unix::fs::MetadataExt;
    match d.symlink_metadata() {
        Ok(m) if m.is_dir() => Ok(format!("{}:{}", m.dev(), m.ino())),
        Ok(_) => Err(format!("{} is not a folder", crate::store::shown(d))),
        Err(e) => Err(format!("cannot read {}, {e}", crate::store::shown(d))),
    }
}

/// #1815: what can log claude in from the caller's environment rather than from a config folder:
/// an API key or token, a refresh token `claude auth login` exchanges, a cloud provider, a Console
/// profile, or a Workload Identity Federation rule and organization
/// (<https://code.claude.com/docs/en/authentication>,
/// <https://code.claude.com/docs/en/env-vars>). The authentication page ranks that pair, both set,
/// above a `/login`, as it does the profile, so each half is here. [`auth_status`] runs with none
/// of them, and with an empty Anthropic configuration folder ([`no_profile_dir`], #2541), so its
/// answer is the folder's own. Each claude [`run_under`] starts runs with none of
/// them too (#1958), as one set in tmux's environment would outrank the folder's login while the
/// tile names the folder's account, and with that empty folder too (#2612).
const LOGIN_ENV: [&str; 13] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_REFRESH_TOKEN",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDE_CODE_USE_MANTLE",
    "CLAUDE_CODE_USE_ANTHROPIC_AWS",
    "CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD",
    "ANTHROPIC_PROFILE",
    "ANTHROPIC_FEDERATION_RULE_ID",
    "ANTHROPIC_ORGANIZATION_ID",
];

/// #2671: whether a variable named `name` changes the session a claude runs, so that `resume
/// restart` refuses to start its claude without it unless the person said yes to that
/// (`--yes=dropped`): one of [`LOGIN_ENV`], which decide what the claude logs in with and which
/// provider bills it, or `ANTHROPIC_BASE_URL`, which decides where its prompts go
/// (<https://code.claude.com/docs/en/env-vars>). Not a member of [`LOGIN_ENV`]: that list is
/// also what each claude [`run_under`] starts runs without, and a base URL set in tmux's
/// environment is the person's own.
pub(crate) fn changes_session(name: &str) -> bool {
    LOGIN_ENV.contains(&name) || name == "ANTHROPIC_BASE_URL"
}

/// #1958: the words [`run_under`] puts after `env`, `-u` and each of [`LOGIN_ENV`], for the tests
/// that build its command.
#[cfg(test)]
pub(crate) const STRIPPED: &str = "-u ANTHROPIC_API_KEY -u ANTHROPIC_AUTH_TOKEN -u CLAUDE_CODE_OAUTH_TOKEN \
    -u CLAUDE_CODE_OAUTH_REFRESH_TOKEN -u CLAUDE_CODE_USE_BEDROCK -u CLAUDE_CODE_USE_VERTEX \
    -u CLAUDE_CODE_USE_FOUNDRY -u CLAUDE_CODE_USE_MANTLE -u CLAUDE_CODE_USE_ANTHROPIC_AWS \
    -u CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD -u ANTHROPIC_PROFILE -u ANTHROPIC_FEDERATION_RULE_ID \
    -u ANTHROPIC_ORGANIZATION_ID";

/// #1815: how long `accounts login` waits for [`auth_status`]'s answer.
pub(crate) const STATUS_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// #1846: how long the accounts picker waits for each folder's [`auth_status`] before its row
/// says the login is unknown.
pub(crate) const PICK_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// #1815, #1846: `claude auth status` for the folder `dir`, the documented login check
/// (<https://code.claude.com/docs/en/cli-reference>): `claude` the program the login window
/// runs, with `CLAUDE_CONFIG_DIR` set to `dir`, or removed for `None`, Claude Code's default
/// `~/.claude`, as that account's claude runs, and none of [`LOGIN_ENV`]. #2541:
/// `ANTHROPIC_CONFIG_DIR` is set to `none`, the empty folder of [`no_profile_dir`], so no
/// Anthropic profile answers for a folder with no login of its own.
pub(crate) fn auth_status(dir: Option<&Path>, claude: &str, none: &Path) -> std::process::Command {
    let mut c = std::process::Command::new(claude);
    c.args(["auth", "status"]);
    match dir {
        Some(d) => c.env("CLAUDE_CONFIG_DIR", d),
        None => c.env_remove("CLAUDE_CONFIG_DIR"),
    };
    for v in LOGIN_ENV {
        c.env_remove(v);
    }
    c.env("ANTHROPIC_CONFIG_DIR", none);
    c
}

/// #2612: [`no_profile_dir`] under the state folder that `state` (`XDG_STATE_HOME`) and `home`
/// (`HOME`) name, or why there is none.
pub(crate) fn no_profile(state: Option<&str>, home: Option<&str>) -> Result<PathBuf, String> {
    crate::msg::state_root(state, home).and_then(|root| no_profile_dir(&root))
}

/// #2541: the name of [`no_profile_dir`]'s folder in the state folder's `tmux-cockpit/`.
const NO_PROFILE: &str = "anthropic-none";

/// #2541: the folder the login checks ([`auth_status`]) and, #2612, the claudes [`run_under`]
/// starts read Anthropic profiles from, [`NO_PROFILE`] under `root`, the state folder's `tmux-cockpit/`. Claude Code reads the
/// active profile from `ANTHROPIC_CONFIG_DIR`, or by default from `~/.config/anthropic`
/// (<https://code.claude.com/docs/en/authentication>), and an active profile there answers
/// `auth status` as logged in for a folder that has no login of its own. The folder is made
/// private when missing ([`own_leaf`](crate::store::own_leaf)). One that cannot be made, is not
/// private, cannot be read or holds anything is the error, and no check or start runs.
pub(crate) fn no_profile_dir(root: &Path) -> Result<PathBuf, String> {
    let dir = root.join(NO_PROFILE);
    crate::store::own_leaf(&dir, crate::store::euid())?;
    let shown = crate::store::shown(&dir);
    let mut held = std::fs::read_dir(&dir).map_err(|e| format!("cannot read {shown}: {e}"))?;
    if held.next().is_some() {
        return Err(format!("{shown} is not empty, so an Anthropic profile could be read from it"));
    }
    Ok(dir)
}

/// The largest settings file Claude Code takes
/// (<https://code.claude.com/docs/en/cli-reference.md>, `--settings`).
const SETTINGS_MAX: u64 = 2 << 20;

/// The text of the settings file at `path`, or why it cannot be read: it cannot be opened, is no
/// regular file or is over [`SETTINGS_MAX`]. A link counts as the file it leads to. The one reader
/// of Claude Code's settings files: a layout restore's `--settings` and [`api_key_helper`]'s files.
pub(crate) fn read_settings(path: &Path) -> Result<String, String> {
    // `read_small` refuses a link, so it gets the file the link leads to
    let file = std::fs::canonicalize(path).map_err(|e| e.to_string())?;
    crate::board::read_small(&file, SETTINGS_MAX)
}

/// #2606: whether the settings `text` sets `apiKeyHelper`, or why that cannot be told: it is no
/// JSON. JSON that is no object sets nothing.
pub(crate) fn sets_api_key_helper(text: &str) -> Result<bool, String> {
    let settings: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
    Ok(settings.get("apiKeyHelper").is_some())
}

/// #2606: the folder of Claude Code's managed settings on Linux and WSL, which holds
/// `managed-settings.json` and an optional `managed-settings.d/`
/// (<https://code.claude.com/docs/en/managed-settings>, "Where each mechanism stores the policy").
/// #2606: the folder of Claude Code's managed settings, `/etc/claude-code` on Linux
/// (<https://code.claude.com/docs/en/managed-settings>), or `COCKPIT_MANAGED_DIR`, a test seam. The
/// one reader of that variable: each command reads it once and hands it to [`api_key_helper`].
pub(crate) fn managed_root() -> PathBuf {
    std::env::var_os("COCKPIT_MANAGED_DIR").map_or_else(|| "/etc/claude-code".into(), PathBuf::from)
}

/// #2606: why claude started under the account folder `dir` would not run on that account's
/// sign-in, or `Ok`. An `apiKeyHelper` outranks a setup-token and a `/login`
/// (<https://code.claude.com/docs/en/authentication>, "Authentication precedence", item 4), and any
/// settings file may set it. Read here: the account's own `settings.json`, then the managed
/// settings under `managed` ([`managed_root`]): `managed-settings.json`, then each `*.json` in
/// `managed-settings.d/` in name order, hidden ones left out, the files Claude Code merges
/// (<https://code.claude.com/docs/en/managed-settings>, "Split a file-based policy across teams").
/// Any file that sets the key refuses, so the merge order does not matter here. A project's
/// settings are left out, by the owner's call on #2606. A missing file sets nothing. One that sets
/// the key is the error that names it, and so is one that cannot be read or is no JSON. The one
/// rule for `accounts start`, the switch's restart, the board's `o` and a layout restore.
pub(crate) fn api_key_helper(managed: &Path, dir: &Path) -> Result<(), String> {
    let mut files = vec![dir.join("settings.json"), managed.join("managed-settings.json")];
    let drop_in = managed.join("managed-settings.d");
    let listed = match std::fs::read_dir(&drop_in) {
        Ok(entries) => drop_ins(entries.map(|e| e.map(|e| e.path()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    };
    files.extend(listed.map_err(|e| {
        let shown = crate::store::shown(&drop_in);
        format!("cannot tell whether {shown} holds a file that sets apiKeyHelper: {e}")
    })?);
    for file in files {
        let shown = crate::store::shown(&file);
        let cannot = |why: String| format!("cannot tell whether {shown} sets apiKeyHelper: {why}");
        if !file.try_exists().map_err(|e| cannot(e.to_string()))? {
            continue;
        }
        if read_settings(&file).and_then(|text| sets_api_key_helper(&text)).map_err(cannot)? {
            return Err(format!("{shown} sets apiKeyHelper, whose key outranks the account's sign-in"));
        }
    }
    Ok(())
}

/// The `*.json` among `listed`, the entries of `managed-settings.d/`, in name order, hidden ones
/// left out. An entry that could not be read is the error, as it could be one that sets the key.
fn drop_ins(listed: impl Iterator<Item = std::io::Result<PathBuf>>) -> std::io::Result<Vec<PathBuf>> {
    let mut json: Vec<PathBuf> = listed
        .collect::<std::io::Result<Vec<PathBuf>>>()?
        .into_iter()
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str());
            name.is_some_and(|n| !n.starts_with('.') && n.ends_with(".json"))
        })
        .collect();
    json.sort();
    Ok(json)
}

/// #1815: what [`auth_status`]'s command `c` says, as the docs give it: exit 0 is logged in,
/// whatever it printed, and exit 1 is not, when it printed what [`logged_out`] reads as such. It
/// waits up to `wait`, then kills it with its group ([`bounded`](crate::panel::capture::bounded)).
/// Any other end is no answer and says what it was: no program to run, exit 1 with anything else
/// (a crash of claude exits 1 too, #1862), another exit, a signal, or no exit in time. Once
/// `go` is false it stops waiting, kills it with its group the same way, and says it was stopped
/// ([`ended_while`](crate::panel::capture::ended_while), #1817).
pub(crate) fn auth_said(c: std::process::Command, wait: std::time::Duration, go: impl Fn() -> bool) -> Result<bool, String> {
    use crate::panel::capture::{ErrOut, Unended, bounded, ended_while, unwaited};
    let run = format!("{} auth status", c.get_program().to_string_lossy());
    let g = bounded(c, ErrOut::Null).map_err(|e| format!("{run} could not run, {e}"))?;
    let (st, out, _) = match ended_while(g, std::time::Instant::now() + wait, &go) {
        Ok(ran) => ran,
        Err(Unended::WaitFailed(e)) => return Err(unwaited(&run, &e)),
        Err(Unended::Late) if !go() => return Err(format!("{run} was stopped")),
        Err(Unended::Late) => return Err(format!("{run} gave no answer in {wait:?}")),
    };
    match st.code() {
        Some(0) => Ok(true),
        Some(1) => logged_out(&out).map(|()| false).map_err(|why| format!("{run} exited 1 {why}")),
        Some(n) => Err(format!("{run} exited {n}")),
        None => Err(format!("{run} was ended by a signal")),
    }
}

/// #1862: the most chars of claude's own words an error of [`logged_out`] shows.
const SHOWN_MAX: usize = 120;

/// #1862: whether `out`, what `claude auth status` printed as it exited 1, says the folder is not
/// logged in, as the docs give it (<https://code.claude.com/docs/en/cli-reference>): JSON whose
/// `authMethod` is `none`. Of JSON that parses, only that field is read or shown, as the JSON can
/// name the account. Else the error says what came back. No output shows nothing more. Output that
/// is not JSON, such as JSON with more text after it, is shown escaped onto one line
/// ([`escaped`](crate::layout::restore::escaped)) and cut to [`SHOWN_MAX`] chars, whatever it
/// holds. JSON with no `authMethod` string shows none of the JSON, only that it holds none. Another
/// `authMethod` shows that value, escaped and cut the same way.
fn logged_out(out: &[u8]) -> Result<(), String> {
    let shown = |s: &str| super::trunc(&crate::layout::restore::escaped(s), SHOWN_MAX);
    let text = String::from_utf8_lossy(out);
    let text = text.trim();
    if text.is_empty() {
        return Err("with no output".into());
    }
    let Ok(said) = serde_json::from_str::<serde_json::Value>(text) else {
        return Err(format!("with output that is not JSON: {}", shown(text)));
    };
    match said.get("authMethod").and_then(serde_json::Value::as_str) {
        Some("none") => Ok(()),
        Some(m) => Err(format!("with authMethod \"{}\", not none", shown(m))),
        None => Err("with JSON that holds no authMethod string".into()),
    }
}

/// [`read`]'s accounts, with none and the log saying why when there is no home to look under or
/// it cannot be read. A fetch calls it once, for its every pane. A pool that could not be read is
/// logged too (#2714).
pub(crate) fn listed() -> Vec<(String, PathBuf)> {
    read()
        .map(|f| {
            log_pool_unread(&f);
            f.accounts
        })
        .unwrap_or_else(|e| {
            super::log(&e);
            vec![]
        })
}

/// #2714: a log line when `found` left a folder out as `@cockpit_pool` could not be read.
pub(crate) fn log_pool_unread(found: &Found) {
    if let Some(e) = &found.pool_unread {
        super::log(&format!(
            "accounts: a folder only @cockpit_pool names is left out, as the pool cannot be read: {e}"
        ));
    }
}

/// The accounts under `home`, each folder resolved, symlinks followed, so a pane's dir matches it
/// however either is spelled: [`MAIN`] for `.claude` when it is a folder, then each
/// `.claude-<name>` folder whose name is ASCII letters, digits, `-` and `_` and is not [`MAIN`],
/// and that [`way_in`] lets in, logged in or not (#1846). Those go all-digit names first, by
/// number, then the rest by their bytes. Every other `.claude` or `.claude-…` entry is skipped,
/// with why, in their paths' order: one that is not a folder or cannot be resolved, a name outside
/// the rule or [`MAIN`], one that resolves to a folder listed before it, and one with no way in.
/// `pool` gives `@cockpit_pool`, called once at most, and only for a folder no other way lets in,
/// so a home of used folders reads no pool (#2714). A `.claude` that is not there at all is
/// nothing to skip. Err when `home` cannot be listed: from the start or partway, as readdir(3)
/// names no entry when it fails, and a list cut short would leave accounts out without a word.
pub(crate) fn find(home: &Path, pool: &dyn Fn() -> Result<String, String>) -> Result<Found, String> {
    let entries = std::fs::read_dir(home)
        .and_then(|d| d.collect::<std::io::Result<Vec<_>>>())
        .map_err(|e| format!("HOME {} cannot be read, {e}", crate::store::shown(home)))?;
    let mut accounts: Vec<(String, PathBuf)> = vec![];
    let mut skipped: Vec<(PathBuf, String)> = vec![];
    let main = super::config_dir_in(home);
    match folder(&main) {
        Ok(d) => accounts.push((MAIN.to_string(), d)),
        Err(_) if main.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) => {}
        Err(why) => skipped.push((main, why)),
    }
    let named = |n: &str| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    let mut more: Vec<(String, PathBuf)> = vec![];
    for e in entries {
        let file = e.file_name();
        let Some(name) = file.to_string_lossy().strip_prefix(PREFIX).map(str::to_string) else {
            continue;
        };
        let found = if name == MAIN {
            Err(format!("clashes with {MAIN}, the name of ~/.claude"))
        } else if !named(&name) {
            Err("bad name, a name is letters, digits, - and _".to_string())
        } else {
            folder(&e.path())
        };
        match found {
            Ok(d) => more.push((name, d)),
            Err(why) => skipped.push((e.path(), why)),
        }
    }
    more.sort_by(|(a, _), (b, _)| order(a).cmp(&order(b)));
    let mut said: Option<Result<String, String>> = None;
    for (n, d) in more {
        let entry = home.join(format!("{PREFIX}{n}"));
        let why = match accounts.iter().find(|(_, o)| *o == d) {
            Some((o, _)) => Some(format!("same folder as {o}")),
            None => way_in(home, &n, &d, &mut || said.get_or_insert_with(pool).clone()).err(),
        };
        match why {
            Some(why) => skipped.push((entry, why)),
            None => accounts.push((n, d)),
        }
    }
    skipped.sort();
    let pool_unread = said.and_then(Result::err);
    Ok(Found {
        accounts,
        skipped,
        pool_unread,
    })
}

/// #2714: whether the `.claude-<name>` folder `dir` under `home` is an account, or why not, so a
/// folder another tool made, such as one that holds only its `settings.json`, is none. One is when
/// [`next_folder`] made it ([`made_number`]), it holds a `projects` folder, as a session of any
/// login leaves, its `.claude.json` holds a login ([`login`]), or `pool`, `@cockpit_pool`'s
/// value, names it. A `.claude.json` that `claude auth status` leaves holds no login, and one that
/// cannot be read is said in the reason, as is a pool that cannot be read. The reason ends with the
/// two ways in, the login as a shell runs it, the folder quoted
/// ([`sh_quote`](crate::msg::sh_quote)). [`made_number`] is asked with the folder spelled as
/// [`made_folder`] spells it, so a `HOME` that ends in `/` still knows a folder Add account made.
fn way_in(home: &Path, name: &str, dir: &Path, pool: &mut dyn FnMut() -> Result<String, String>) -> Result<(), String> {
    let spelled = home.to_string_lossy();
    if made_number(&spelled, &format!("{spelled}/{PREFIX}{name}")).is_some() || dir.join("projects").is_dir() {
        return Ok(());
    }
    let login = match login(&global_config(home, Some(dir))) {
        Ok(Some(_)) => return Ok(()),
        Ok(None) => String::new(),
        Err(e) => format!(", {e}"),
    };
    let pool = match pool() {
        Ok(raw) if raw.split_whitespace().any(|n| n == name) => return Ok(()),
        Ok(_) => String::new(),
        Err(e) => format!(", and @cockpit_pool cannot be read, {e}"),
    };
    let dir = crate::msg::sh_quote(&home.join(format!("{PREFIX}{name}")).display().to_string());
    Err(format!(
        "never used, no login in its .claude.json and no projects folder{login}{pool}: log in once with CLAUDE_CONFIG_DIR={dir} claude, or name {name} in @cockpit_pool"
    ))
}

/// `p` resolved, symlinks followed, when it is a folder, else why not.
fn folder(p: &Path) -> Result<PathBuf, String> {
    match std::fs::canonicalize(p) {
        Ok(d) if d.is_dir() => Ok(d),
        Ok(_) => Err("not a folder".to_string()),
        Err(e) => Err(format!("cannot be resolved, {e}")),
    }
}

/// The sort key of a `.claude-<name>` account: an all-digit name first, by its number (its length
/// once leading zeros go, then its digits), then any other by its bytes.
fn order(name: &str) -> (bool, usize, &str) {
    let digits = name.bytes().all(|b| b.is_ascii_digit());
    (!digits, if digits { name.trim_start_matches('0').len() } else { 0 }, name)
}

/// The words that run `claude`, the program, under the account whose config dir is `dir`:
/// `env -u <name>... 'CLAUDE_CONFIG_DIR=<dir>' '<claude>'`, or for `None`, Claude Code's default,
/// `env -u <name>... -u CLAUDE_CONFIG_DIR '<claude>'`: set, Claude Code would look for its global
/// config in that dir and not in home. Each `<name>` is one of [`LOGIN_ENV`], removed so that
/// claude runs on the folder's own login (#1958). The setting `CLAUDE_CONFIG_DIR=<dir>` and the
/// program are each one quoted word, as tmux runs a lone command through the shell. Each `<name>`
/// is a fixed identifier and goes unquoted. A program that holds `=` is refused: `env` reads such
/// a word before its command as a setting and would run no claude. So is one that starts with
/// `-`, which `env -u` and a script's `#!` interpreter read as an option (#1761). The one rule for
/// `accounts start` (#1724) and a layout restore (#1691).
///
/// #2612: `profiles`, for a start, is the empty folder of [`no_profile_dir`], set as
/// `ANTHROPIC_CONFIG_DIR` after the other words, since `env` takes no option after a setting.
/// Claude Code reads the active Anthropic profile from that folder. One whose auth mode is
/// `oidc_federation` ranks above the folder's `/login`, and a `user_oauth` one takes over once that
/// login no longer works (<https://code.claude.com/docs/en/authentication>, "Anthropic profiles
/// and federation credentials"): the pane would run and bill on the profile's organization while
/// its tile names the folder's account. `None` is Add account's login and setup-token, which leave
/// it as it is: a sign-in to a Console account without an API key is kept as a profile, outside
/// the folder, and would land in the empty one.
pub(crate) fn run_under(dir: Option<&str>, claude: &str, profiles: Option<&Path>) -> Result<String, String> {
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
    let strip = LOGIN_ENV.map(|v| format!("-u {v}")).join(" ");
    let none = profiles
        .map(|p| format!(" {}", sh_quote(&format!("ANTHROPIC_CONFIG_DIR={}", p.display()))))
        .unwrap_or_default();
    Ok(format!("env {strip} {cfg}{none} {}", sh_quote(claude)))
}

/// The name of the account in `listed` whose dir is `cfg`, a pane's `@cockpit_cfg`, resolved; an
/// empty `cfg` is Claude Code's default dir. `?` when `unseen`: the pane's hooks ran under Claude
/// Code's env scrub and saw no dir, so the default is not assumed. `None` when no account is listed
/// or none has that dir.
pub(crate) fn name_of(listed: &[(String, PathBuf)], cfg: &str, unseen: bool) -> Option<String> {
    if listed.is_empty() {
        return None;
    }
    if unseen {
        return Some(UNSEEN.to_string());
    }
    let dir = super::account_dir(cfg, std::env::var("HOME").ok().as_deref())?;
    let dir = std::fs::canonicalize(dir).ok()?;
    listed.iter().find(|(_, d)| *d == dir).map(|(n, _)| n.clone())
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
/// file that cannot be read or a folder the store refuses.
pub(crate) type Kept = Result<Option<String>, String>;

/// #1603: the newest reading kept for `name` under `root`, the state folder's `tmux-cockpit/`,
/// without its newline: `None` with no file, and why for a file that cannot be read. An
/// `accounts/` folder that [`crate::store::present_dir`] refuses gives its refusal as the why, for
/// every account: the hook writes nothing there (#1921).
pub fn reading(root: &Path, name: &str) -> Kept {
    use std::io::Read;
    let dir = root.join(DIR);
    if !crate::store::present_dir(&dir, crate::store::euid())? {
        return Ok(None);
    }
    let path = dir.join(name);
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

/// #1725: the accounts `@cockpit_pool`, `raw`, names for the switch, in its order, each one of
/// `listed`. Unset or blank, a name no account has, or a name given twice is refused with why:
/// the switch moves no pane until the pool names where it may go, so an account left out, such as a
/// work login, never takes a pane.
pub(crate) fn pool(raw: &str, listed: &[(String, PathBuf)]) -> Result<Vec<String>, String> {
    let names: Vec<String> = raw.split_whitespace().map(String::from).collect();
    if names.is_empty() {
        return Err(
            r#"no @cockpit_pool: set it to the accounts the switch may use, in order, as in set -g @cockpit_pool "main 2 3""#.into(),
        );
    }
    for (i, n) in names.iter().enumerate() {
        if !listed.iter().any(|(l, _)| l == n) {
            return Err(format!(
                "@cockpit_pool names {n:?}, which is not an account (cockpit-tui accounts lists them)"
            ));
        }
        if names[..i].contains(n) {
            return Err(format!("@cockpit_pool names {n:?} twice"));
        }
    }
    Ok(names)
}

/// #1725: the account the switch moves a pane on `current` to, fill-first: the first of `pool`,
/// in its order, that is not `current` and that its reading, as `said` gives it, keeps open. An
/// account with no reading, or whose every window has reset since, is open. A reading that cannot
/// be read, or that is no reading, stops the pick with why: the switch cannot tell whether that
/// account is open. #2696: an account in `passed`, which the switch passed over as not logged in,
/// is not picked. With none open, each other account and how long it stays closed, or that it is
/// not logged in.
pub(crate) fn next_open(pool: &[String], current: &str, passed: &[String], said: impl Fn(&str) -> Said) -> Result<String, String> {
    let mut closed = Vec::new();
    for n in pool.iter().filter(|n| *n != current) {
        if passed.contains(n) {
            closed.push(format!("{n} not logged in"));
            continue;
        }
        match said(n) {
            s @ (Said::Unreadable(_) | Said::NotReading(_)) => {
                let why = s.words().unwrap_or_default();
                return Err(format!("account {n}: {why}, so the switch cannot tell whether it is open"));
            }
            s => match s.closed() {
                None => return Ok(n.clone()),
                Some(left) => closed.push(format!("{n} closed {}", super::fmt_dur(left))),
            },
        }
    }
    if closed.is_empty() {
        Err(format!("@cockpit_pool names no account but {current}"))
    } else {
        Err(format!("no other account in @cockpit_pool is open: {}", closed.join(", ")))
    }
}

/// #1604: whether `@cockpit_switch` asks for auto mode, the one mode rule of its two triggers: a
/// turn's end (`cockpit-tui accounts auto`) and an account's closing edge (`acct-note`). Unset or
/// `key`, the switch is the board's `m` alone: `false`. `auto`: `true`. Any other value, and a
/// tmux that does not answer, is an error.
pub(crate) fn switch_mode() -> Result<bool, String> {
    let mode = super::global_option("@cockpit_switch")?;
    match mode.as_str() {
        "" | "key" => Ok(false),
        "auto" => Ok(true),
        v => Err(format!("@cockpit_switch is {v:?}: key or auto")),
    }
}

/// An account's global config, where Claude Code keeps its login's identity and each folder's
/// trust: `<home>/.claude.json` for [`MAIN`], `dir` `None`, which runs with CLAUDE_CONFIG_DIR
/// unset, and `<dir>/.claude.json` for any other.
pub(crate) fn global_config(home: &Path, dir: Option<&Path>) -> PathBuf {
    dir.unwrap_or(home).join(".claude.json")
}

/// The [`global_config`] of the account `name`, whose folder is `dir`: [`MAIN`] runs with
/// CLAUDE_CONFIG_DIR unset, so its global config is in home.
pub(crate) fn account_config(home: &Path, name: &str, dir: &Path) -> PathBuf {
    global_config(home, (name != MAIN).then_some(dir))
}

/// #1817: the login a global config names: its `oauthAccount`'s `emailAddress`, and its
/// `organizationUuid` when that is a string.
#[derive(Debug, PartialEq)]
pub(crate) struct Login {
    pub(crate) email: String,
    pub(crate) org: Option<String>,
}

impl Login {
    /// #1817: whether `other` is the same login: the same email in the same organization, both
    /// given. The same email in another organization, or with an organization missing on either
    /// side, is not, as one email can hold a login in each organization.
    pub(crate) fn same(&self, other: &Login) -> bool {
        self.email == other.email && self.org.is_some() && self.org == other.org
    }
}

/// The login a global config's text `config` names ([`Login`]), from one parse of its
/// `oauthAccount`: the values of the file read besides the trust. The other values stay raw, never
/// parsed: a project can hold MCP servers with their secrets. Err for a text that is not a JSON
/// object, saying where the parse stopped and nothing of the text. `None` for an object whose
/// `oauthAccount` is not there, is not an object or holds no `emailAddress` string, as an API key
/// or token login leaves it. The accounts picker draws the email, and Add account's window prints
/// it; nothing logs it.
pub(crate) fn login_in(config: &str) -> Result<Option<Login>, String> {
    type Raw<'a> = std::collections::BTreeMap<String, &'a serde_json::value::RawValue>;
    let top: Raw<'_> =
        serde_json::from_str(config).map_err(|e| format!("it is not a JSON object (line {}, column {})", e.line(), e.column()))?;
    let Some(account) = top.get("oauthAccount").and_then(|a| serde_json::from_str::<Raw<'_>>(a.get()).ok()) else {
        return Ok(None);
    };
    let Some(email) = account.get("emailAddress").and_then(|e| serde_json::from_str(e.get()).ok()) else {
        return Ok(None);
    };
    let org = account.get("organizationUuid").and_then(|o| serde_json::from_str(o.get()).ok());
    Ok(Some(Login { email, org }))
}

/// [`login_in`] of the file at `path`, an account's [`global_config`]. No file is `None`, no
/// login written there; a file that cannot be read, or whose text is not a JSON object, is Err
/// with why.
pub(crate) fn login(path: &Path) -> Result<Option<Login>, String> {
    let shown = crate::store::shown(path);
    match std::fs::read_to_string(path) {
        Ok(text) => login_in(&text).map_err(|e| format!("{shown}: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{shown} cannot be read, {e}")),
    }
}

/// What an account's kept reading says at `now`, each window held against `lines`: the line
/// `cockpit-tui accounts` prints for the account, and its row in the accounts picker.
#[derive(Debug, PartialEq)]
pub(crate) enum Said {
    /// The file cannot be read, and why.
    Unreadable(String),
    /// No file: no pane on the account has passed its allowance to the status line yet.
    Nothing,
    /// The file's text, which is no reading.
    NotReading(String),
    /// Every window has reset since the reading.
    Reset,
    /// The windows still open, and how long the account stays closed ([`closed_for`]). One of
    /// the two at least: in its grace a closed account has no window open.
    Open(Option<super::Allowance>, Option<u64>),
}

pub(crate) fn said(kept: Kept, now: u64, lines: super::Lines) -> Said {
    match kept {
        Err(e) => Said::Unreadable(e),
        Ok(None) => Said::Nothing,
        Ok(Some(r)) if super::reading_fields(&r).is_none() => Said::NotReading(r),
        Ok(Some(r)) => match (super::Allowance::parse(&r, now, lines), closed_for(&r, now)) {
            (None, None) => Said::Reset,
            (open, closed) => Said::Open(open, closed),
        },
    }
}

impl Said {
    /// #1604: how long the reading keeps the account closed, `None` while it does not: the one
    /// closed rule that the switch's pick ([`next_open`]), auto mode at a turn's end and
    /// `acct-note`'s closing edge read.
    pub(crate) fn closed(&self) -> Option<u64> {
        match self {
            Said::Open(_, closed) => *closed,
            _ => None,
        }
    }

    /// The words for an account with no window open to show: why there is none, or how long it
    /// stays closed. `None` while a window is open.
    pub(crate) fn words(&self) -> Option<String> {
        match self {
            Said::Unreadable(e) => Some(format!("cannot read its reading: {e}")),
            Said::Nothing => Some("no reading".into()),
            Said::NotReading(r) => Some(format!("not a reading: {r:?}")),
            Said::Reset => Some("reset since its reading".into()),
            Said::Open(None, Some(s)) => Some(format!("closed {}", super::fmt_dur(*s))),
            Said::Open(..) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DIR, Login, MAIN, STRIPPED, account_config, api_key_helper, auth_said, auth_status, closed_for, drop_ins, find, global_config,
        login_in, made_mark, made_number, next_folder, no_profile_dir, reading, run_under,
    };

    // the tests' write of a fake to exec (#2698)
    mod exec {
        include!("../../tests/fake/exec.rs");
    }

    /// #2671: a base URL changes the session as a login variable does, and PATH does not.
    #[test]
    fn a_base_url_changes_the_session() {
        assert!(super::changes_session("ANTHROPIC_BASE_URL"));
        assert!(super::changes_session("ANTHROPIC_API_KEY"));
        assert!(!super::changes_session("PATH"));
    }

    /// main runs with CLAUDE_CONFIG_DIR unset, so its global config is in home; another account's is
    /// in its folder.
    #[test]
    fn an_accounts_global_config_is_in_home_for_main_and_in_its_folder_else() {
        let home = std::path::Path::new("/h");
        assert_eq!(global_config(home, None), std::path::Path::new("/h/.claude.json"));
        let dir = std::path::Path::new("/h/.claude-2");
        assert_eq!(global_config(home, Some(dir)), std::path::Path::new("/h/.claude-2/.claude.json"));
        let main = std::path::Path::new("/h/.claude");
        assert_eq!(account_config(home, MAIN, main), std::path::Path::new("/h/.claude.json"));
        assert_eq!(account_config(home, "2", dir), std::path::Path::new("/h/.claude-2/.claude.json"));
    }

    /// Only `oauthAccount`'s `emailAddress` and `organizationUuid` come back, from a file whose
    /// projects hold MCP servers with a secret in their env. Every address here is made up.
    #[test]
    fn the_login_is_oauth_accounts_email_address_and_organization_and_nothing_else() {
        let login = |email: &str, org: Option<&str>| {
            Ok(Some(Login {
                email: email.into(),
                org: org.map(str::to_string),
            }))
        };
        let config = r#"{"numStartups":3,"projects":{"/w":{"mcpServers":{"x":{"env":{"TOKEN":"zz-not-a-secret"}}},"hasTrustDialogAccepted":true}},"oauthAccount":{"accountUuid":"u-1","emailAddress":"alex@example.com","organizationUuid":"org-1","organizationName":"Example"}}"#;
        assert_eq!(login_in(config), login("alex@example.com", Some("org-1")));
        assert_eq!(
            login_in(r#"{"oauthAccount":{"emailAddress":"a\u0040b.example"}}"#),
            login("a@b.example", None),
            "JSON's escapes, and no organization"
        );
        assert_eq!(
            login_in(r#"{"oauthAccount":{"emailAddress":"alex@example.com","organizationUuid":7}}"#),
            login("alex@example.com", None),
            "an organization that is not a string is none"
        );
        assert_eq!(
            login_in(r#"{"projects":{}}"#),
            Ok(None),
            "no oauthAccount, as an API-key login leaves"
        );
        assert_eq!(
            login_in(r#"{"oauthAccount":{"accountUuid":"u-1","organizationUuid":"org-1"}}"#),
            Ok(None),
            "no emailAddress"
        );
        assert_eq!(login_in(r#"{"oauthAccount":{"emailAddress":7}}"#), Ok(None), "not a string");
        assert_eq!(
            login_in(r#"{"oauthAccount":"alex@example.com"}"#),
            Ok(None),
            "oauthAccount not an object"
        );
        // #1817: a text that is no JSON object is an error that says where, and none of the text
        for config in ["[1]", "", r#"{"oauthAccount":"#, r#""zz-secret""#] {
            let e = login_in(config).unwrap_err();
            assert!(e.starts_with("it is not a JSON object (line 1, column "), "{config:?}: {e}");
            assert!(!e.contains("zz-secret"), "{config:?}: {e}");
        }
    }

    /// #1817: a global config that is not there is no login; one that cannot be read, or that is
    /// no JSON object, is an error naming the file.
    #[test]
    fn a_login_file_not_there_is_none_and_one_that_cannot_be_read_says_why() {
        let h = home("login-file");
        let cfg = |d: &str| h.0.join(d).join(".claude.json");
        assert_eq!(super::login(&cfg(".claude-2")), Ok(None), "no file");
        std::fs::write(cfg(".claude-10"), "{not json").unwrap();
        let e = super::login(&cfg(".claude-10")).unwrap_err();
        assert!(
            e.contains(".claude-10/.claude.json: it is not a JSON object (line 1, column "),
            "{e}"
        );
        std::fs::create_dir(cfg(".claude-b")).unwrap();
        let e = super::login(&cfg(".claude-b")).unwrap_err();
        assert!(e.contains(".claude-b/.claude.json cannot be read, "), "{e}");
        std::fs::write(cfg(".claude"), r#"{"oauthAccount":{"emailAddress":"alex@example.com"}}"#).unwrap();
        let ok = super::login(&cfg(".claude")).map(|l| l.map(|l| l.email));
        assert_eq!(ok, Ok(Some("alex@example.com".to_string())));
    }

    /// #1817: a login is the same as another only with the same email in the same organization,
    /// both given.
    #[test]
    fn a_login_is_the_same_only_with_its_email_and_both_organizations_equal() {
        let l = |email: &str, org: Option<&str>| Login {
            email: email.into(),
            org: org.map(str::to_string),
        };
        let one = l("alex@example.com", Some("org-1"));
        assert!(one.same(&l("alex@example.com", Some("org-1"))), "the same email and organization");
        assert!(!one.same(&l("alex@example.com", Some("org-2"))), "another organization");
        assert!(!one.same(&l("sam@example.com", Some("org-1"))), "another email");
        assert!(!one.same(&l("alex@example.com", None)), "no organization on the other");
        assert!(!l("alex@example.com", None).same(&one), "no organization on this one");
        assert!(!l("alex@example.com", None).same(&l("alex@example.com", None)), "none on either");
    }

    /// One rule for running claude under an account (#1724, #1691): each login variable removed
    /// (#1958), then the dir set, or Claude Code's default with the variable unset, then for a
    /// start the empty profile folder (#2612), the program quoted. A login names no profile folder.
    #[test]
    fn run_under_sets_or_unsets_the_accounts_dir() {
        let none = std::path::Path::new("/s/anthropic-none's");
        let set =
            format!(r"env {STRIPPED} 'CLAUDE_CONFIG_DIR=/h/.claude-2'\''s' 'ANTHROPIC_CONFIG_DIR=/s/anthropic-none'\''s' '/o p/claude'");
        assert_eq!(
            run_under(Some("/h/.claude-2's"), "/o p/claude", Some(none)).as_deref(),
            Ok(set.as_str())
        );
        let unset = format!(r"env {STRIPPED} -u CLAUDE_CONFIG_DIR 'ANTHROPIC_CONFIG_DIR=/s/anthropic-none'\''s' 'claude'");
        assert_eq!(run_under(None, "claude", Some(none)).as_deref(), Ok(unset.as_str()));
        let login = format!(r"env {STRIPPED} 'CLAUDE_CONFIG_DIR=/h/.claude-2' 'claude'");
        assert_eq!(run_under(Some("/h/.claude-2"), "claude", None).as_deref(), Ok(login.as_str()));
        // env reads a word with `=` before its command as a setting, and would run no claude
        assert_eq!(
            run_under(None, "/o=p/claude", Some(none)),
            Err("COCKPIT_CLAUDE \"/o=p/claude\" holds =, which env reads as a setting".into())
        );
        // env -u, and a script's interpreter, read one that starts with `-` as an option
        assert_eq!(
            run_under(None, "-zz/claude", Some(none)),
            Err("COCKPIT_CLAUDE \"-zz/claude\" starts with -, which env -u or a script's #! interpreter reads as an option".into())
        );
    }
    use std::path::{Path, PathBuf};

    /// A home with `.claude` and the folders `.claude-2`, `.claude-10` and `.claude-b`, none
    /// holding a login file, removed on drop. `.claude-b`, a name no add makes, holds a `projects`
    /// folder, which lets it in (#2714).
    struct Home(PathBuf);
    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    /// A new home for the tag, its own each call: the lib's tests run side by side, so the
    /// folder's name holds a per-process count too, and two calls with one tag never share, or
    /// wipe, one home (#2716).
    fn home(tag: &str) -> Home {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let h = std::env::temp_dir().join(format!("cockpit-accounts-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&h);
        std::fs::create_dir_all(h.join(".claude")).unwrap();
        for n in ["2", "10", "b/projects"] {
            claude_dir(&h, n);
        }
        Home(std::fs::canonicalize(&h).unwrap())
    }
    /// #2716: two homes with one tag are two folders, and the second leaves the first's files.
    #[test]
    fn one_home_tag_twice_gives_two_homes_and_neither_wipes_the_other() {
        let a = home("home-tag-twice");
        std::fs::write(a.0.join("mark"), "a").unwrap();
        let b = home("home-tag-twice");
        assert_ne!(a.0, b.0, "two homes with one tag share one folder");
        assert!(a.0.join("mark").exists(), "the second home with a tag wiped the first's folder");
    }
    /// A pool for [`find`] that fails the test when read: each folder here has another way in.
    fn unread() -> Result<String, String> {
        panic!("the pool was read")
    }
    /// The folder `.claude-<n>` under `h`.
    fn claude_dir(h: &Path, n: &str) {
        std::fs::create_dir_all(h.join(format!(".claude-{n}"))).unwrap();
    }
    fn names(v: &[(String, PathBuf)]) -> Vec<(&str, &Path)> {
        v.iter().map(|(n, d)| (n.as_str(), d.as_path())).collect()
    }
    fn want<'a>(h: &Path, v: &[(&'a str, &str)]) -> Vec<(&'a str, PathBuf)> {
        v.iter().map(|(n, d)| (*n, h.join(d))).collect()
    }

    /// #1814: `main` first, then the `.claude-<name>` folders, all-digit names by number, though
    /// none holds a login file (#1846).
    #[test]
    fn the_accounts_are_the_default_folder_then_each_claude_folder() {
        let h = home("find");
        let w = want(
            &h.0,
            &[("main", ".claude"), ("2", ".claude-2"), ("10", ".claude-10"), ("b", ".claude-b")],
        );
        let got = find(&h.0, &unread).unwrap();
        assert_eq!(names(&got.accounts), w.iter().map(|(n, d)| (*n, d.as_path())).collect::<Vec<_>>());
        assert!(got.skipped.is_empty(), "{:?}", got.skipped);
    }

    /// #1814: a name outside the rule, one named `main`, a file, a dangling link and a link to a
    /// folder already listed are no accounts, and each is skipped with why. An empty `.claude-3` is
    /// one (#1846), as Add account names it (#2714).
    #[test]
    fn a_bad_name_or_one_listed_already_is_no_account() {
        let h = home("skip");
        for n in ["3", "a.b", "main", ""] {
            claude_dir(&h.0, n);
        }
        std::fs::write(h.0.join(".claude-f"), "").unwrap();
        std::os::unix::fs::symlink(h.0.join("gone"), h.0.join(".claude-g")).unwrap();
        std::os::unix::fs::symlink(h.0.join(".claude-2"), h.0.join(".claude-l")).unwrap();
        let found = find(&h.0, &unread).unwrap();
        let got: Vec<&str> = found.accounts.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(got, ["main", "2", "3", "10", "b"]);
        let why: Vec<(PathBuf, &str)> = found.skipped.iter().map(|(p, w)| (p.clone(), w.as_str())).collect();
        let bad = "bad name, a name is letters, digits, - and _";
        let want: Vec<(PathBuf, &str)> = [
            (".claude-", bad),
            (".claude-a.b", bad),
            (".claude-f", "not a folder"),
            (".claude-g", "cannot be resolved, No such file or directory (os error 2)"),
            (".claude-l", "same folder as 2"),
            (".claude-main", "clashes with main, the name of ~/.claude"),
        ]
        .iter()
        .map(|(f, w)| (h.0.join(f), *w))
        .collect();
        assert_eq!(why, want);
    }

    /// #1814: with no `.claude` folder the others are listed alone, and a link to one is followed.
    /// No `.claude` at all is nothing to skip; a `.claude` that is a file is skipped, with why.
    #[test]
    fn with_no_default_folder_the_others_are_listed_alone() {
        let h = home("nomain");
        std::fs::remove_dir_all(h.0.join(".claude")).unwrap();
        std::fs::rename(h.0.join(".claude-b"), h.0.join("real-b")).unwrap();
        std::os::unix::fs::symlink(h.0.join("real-b"), h.0.join(".claude-b")).unwrap();
        let w = want(&h.0, &[("2", ".claude-2"), ("10", ".claude-10"), ("b", "real-b")]);
        let w: Vec<(&str, &Path)> = w.iter().map(|(n, d)| (*n, d.as_path())).collect();
        let got = find(&h.0, &unread).unwrap();
        assert_eq!(names(&got.accounts), w);
        assert!(got.skipped.is_empty(), "no .claude is nothing to skip: {:?}", got.skipped);
        std::fs::write(h.0.join(".claude"), "").unwrap();
        let got = find(&h.0, &unread).unwrap();
        assert_eq!(names(&got.accounts), w);
        assert_eq!(got.skipped, [(h.0.join(".claude"), "not a folder".to_string())]);
    }

    /// #2714: the two ways in that end the reason the folder `.claude-<n>` under `h`, never
    /// used, is skipped: the login with the folder set, single-quoted as a shell reads it, as no
    /// path here holds a quote, and the pool.
    fn ways_in(h: &Path, n: &str) -> String {
        let dir = h.join(format!(".claude-{n}")).display().to_string();
        format!(": log in once with CLAUDE_CONFIG_DIR='{dir}' claude, or name {n} in @cockpit_pool")
    }
    /// #2714: why that folder is skipped, `more` said before the two ways in.
    fn never_used(h: &Path, n: &str, more: &str) -> String {
        format!(
            "never used, no login in its .claude.json and no projects folder{more}{}",
            ways_in(h, n)
        )
    }
    /// The folder `.claude-<n>` under `h`, holding each of `files`, a name and its text.
    fn folder_with(h: &Path, n: &str, files: &[(&str, &str)]) {
        claude_dir(h, n);
        for (f, text) in files {
            std::fs::write(h.join(format!(".claude-{n}/{f}")), text).unwrap();
        }
    }
    /// A pool that names no account.
    fn empty_pool() -> Result<String, String> {
        Ok(String::new())
    }
    fn is_listed(found: &super::Found, n: &str) -> bool {
        found.accounts.iter().any(|(a, _)| a == n)
    }
    /// Why `find` skipped `.claude-<n>` under `h`, if it did.
    fn why_skipped<'a>(found: &'a super::Found, h: &Path, n: &str) -> Option<&'a str> {
        let entry = h.join(format!(".claude-{n}"));
        found.skipped.iter().find(|(p, _)| *p == entry).map(|(_, w)| w.as_str())
    }

    /// #2714: a folder another tool made, holding only its `settings.json`, is no account.
    #[test]
    fn a_foreign_folder_with_only_its_settings_is_no_account() {
        let h = home("foreign");
        folder_with(&h.0, "mem", &[("settings.json", "{}")]);
        let found = find(&h.0, &empty_pool).unwrap();
        assert!(!is_listed(&found, "mem"));
        assert_eq!(why_skipped(&found, &h.0, "mem"), Some(never_used(&h.0, "mem", "").as_str()));
    }

    /// #2714: the same with a `.claude.json` that holds no login, as `claude auth status` leaves
    /// it, is no account either.
    #[test]
    fn a_claude_json_with_no_login_is_no_account() {
        let h = home("status");
        folder_with(
            &h.0,
            "st",
            &[("settings.json", "{}"), (".claude.json", r#"{"numStartups":0,"userID":"u"}"#)],
        );
        let found = find(&h.0, &empty_pool).unwrap();
        assert!(!is_listed(&found, "st"));
        assert_eq!(why_skipped(&found, &h.0, "st"), Some(never_used(&h.0, "st", "").as_str()));
    }

    /// #2714: a folder named as Add account names one is an account whatever it holds: empty, or
    /// with only its `settings.json`.
    #[test]
    fn a_folder_add_account_names_is_one_whatever_it_holds() {
        let h = home("made-any");
        claude_dir(&h.0, "5");
        folder_with(&h.0, "7", &[("settings.json", "{}")]);
        let found = find(&h.0, &empty_pool).unwrap();
        assert!(is_listed(&found, "5") && is_listed(&found, "7"), "{:?}", found.skipped);
    }

    /// #2714: a folder never used is an account when `@cockpit_pool` names it.
    #[test]
    fn a_folder_the_pool_names_is_one() {
        let h = home("pool");
        claude_dir(&h.0, "q");
        let found = find(&h.0, &|| Ok("main q".into())).unwrap();
        assert!(is_listed(&found, "q"), "{:?}", found.skipped);
    }

    /// #2714: a login in a folder's `.claude.json` makes it an account.
    #[test]
    fn a_login_in_its_claude_json_makes_a_folder_one() {
        let h = home("login");
        folder_with(&h.0, "o", &[(".claude.json", r#"{"oauthAccount":{"emailAddress":"a@b.c"}}"#)]);
        let found = find(&h.0, &empty_pool).unwrap();
        assert!(is_listed(&found, "o"), "{:?}", found.skipped);
    }

    /// #2714: a `projects` folder, as a session on any login leaves, makes a folder an account.
    #[test]
    fn a_projects_folder_makes_a_folder_one() {
        let h = home("projects");
        claude_dir(&h.0, "p/projects");
        let found = find(&h.0, &empty_pool).unwrap();
        assert!(is_listed(&found, "p"), "{:?}", found.skipped);
    }

    /// #2714: a hand-named folder never used and not in the pool is out, `.claude-0042` too, whose
    /// number Add account spells with no zero, and each says the two ways to let it in.
    #[test]
    fn a_hand_named_folder_never_used_and_not_pooled_says_both_ways_in() {
        let h = home("hand");
        for n in ["x", "0042"] {
            claude_dir(&h.0, n);
        }
        let found = find(&h.0, &|| Ok("main".into())).unwrap();
        for n in ["x", "0042"] {
            assert!(!is_listed(&found, n), "{n}");
            assert_eq!(why_skipped(&found, &h.0, n), Some(never_used(&h.0, n, "").as_str()), "{n}");
        }
    }

    /// #2714: a `.claude.json` that cannot be read is said in the reason.
    #[test]
    fn a_claude_json_that_cannot_be_read_is_said_in_the_reason() {
        let h = home("badjson");
        folder_with(&h.0, "bad", &[(".claude.json", "{not json")]);
        let found = find(&h.0, &empty_pool).unwrap();
        let why = why_skipped(&found, &h.0, "bad").unwrap_or_default();
        let cut = format!(
            "never used, no login in its .claude.json and no projects folder, {}: it is not a JSON object (line 1, column ",
            h.0.join(".claude-bad/.claude.json").display()
        );
        assert!(why.starts_with(&cut) && why.ends_with(&ways_in(&h.0, "bad")), "{why}");
    }

    /// #2714: the pool is read once for all the folders that need it, and a pool tmux cannot give
    /// is said in each one's reason.
    #[test]
    fn the_pool_is_read_once_and_a_pool_tmux_cannot_give_is_said() {
        let h = home("shut");
        folder_with(&h.0, "mem", &[("settings.json", "{}")]);
        claude_dir(&h.0, "x");
        let reads = std::cell::Cell::new(0);
        let found = find(&h.0, &|| {
            reads.set(reads.get() + 1);
            Err("tmux is gone".into())
        })
        .unwrap();
        assert_eq!(reads.get(), 1);
        let more = ", and @cockpit_pool cannot be read, tmux is gone";
        assert_eq!(why_skipped(&found, &h.0, "mem"), Some(never_used(&h.0, "mem", more).as_str()));
        assert_eq!(why_skipped(&found, &h.0, "x"), Some(never_used(&h.0, "x", more).as_str()));
    }

    /// #2714: a pool that could not be read, when a folder needed it, is kept in what `find` found,
    /// and a caller's reason that a name is not there says it, as the name may be one only the pool
    /// names. With the pool read, or not needed, the reason is the caller's alone.
    #[test]
    fn a_name_not_found_says_the_pool_could_not_be_read() {
        let h = home("unread");
        claude_dir(&h.0, "x");
        let why = || "\"x\" is not an account".to_string();
        let shut = find(&h.0, &|| Err("tmux is gone".into())).unwrap();
        assert_eq!(
            shut.with_pool_note(why()),
            "\"x\" is not an account (a folder only @cockpit_pool names is left out, as the pool cannot be read: tmux is gone)"
        );
        assert_eq!(find(&h.0, &empty_pool).unwrap().with_pool_note(why()), why());
    }

    /// #2714: the advice to log in names the folder quoted as a shell reads it, so it works as
    /// typed though the folder's path holds a single quote.
    #[test]
    fn the_advice_quotes_the_folder_as_a_shell_reads_it() {
        let h = home("it's");
        claude_dir(&h.0, "x");
        let found = find(&h.0, &empty_pool).unwrap();
        let dir = h.0.join(".claude-x").display().to_string().replace('\'', r"'\''");
        let set = format!(": log in once with CLAUDE_CONFIG_DIR='{dir}' claude, or name x in @cockpit_pool");
        let why = why_skipped(&found, &h.0, "x").unwrap_or_default();
        assert!(why.ends_with(&set), "{why}");
    }

    /// #2714: the advice's login, run by a shell as it is printed, starts claude with the folder
    /// as its CLAUDE_CONFIG_DIR, though the folder's path holds a space and a single quote. The
    /// claude is a stub on PATH that prints that variable.
    #[test]
    fn the_advice_s_login_runs_claude_on_the_folder_as_printed() {
        let h = home("run it's");
        claude_dir(&h.0, "x");
        let found = find(&h.0, &empty_pool).unwrap();
        let why = why_skipped(&found, &h.0, "x").unwrap_or_default();
        let login = why
            .split_once(": log in once with ")
            .and_then(|(_, rest)| rest.strip_suffix(", or name x in @cockpit_pool"))
            .unwrap_or_else(|| panic!("no login in the reason: {why}"));
        let bin = h.0.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        exec::write_exec(&bin.join("claude"), "#!/bin/sh\nprintf '%s' \"$CLAUDE_CONFIG_DIR\"\n");
        let o = std::process::Command::new("/bin/sh")
            .args(["-c", login])
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env_remove("CLAUDE_CONFIG_DIR")
            .output()
            .unwrap();
        let got = (o.status.code(), String::from_utf8_lossy(&o.stdout).into_owned());
        let want = (Some(0), h.0.join(".claude-x").display().to_string());
        assert_eq!(got, want, "{login}: {}", String::from_utf8_lossy(&o.stderr));
    }

    /// #2714: a HOME that ends in `/` still knows a folder Add account made, as Add account spells
    /// it under that HOME.
    #[test]
    fn a_home_ending_in_a_slash_still_knows_a_folder_add_account_made() {
        let h = home("slash");
        claude_dir(&h.0, "5");
        let found = find(Path::new(&format!("{}/", h.0.display())), &empty_pool).unwrap();
        assert!(is_listed(&found, "5"), "{:?}", found.skipped);
    }

    /// #2714: a pool that names a folder never used lets it in, so the pool's own check takes it.
    #[test]
    fn a_pool_naming_a_never_used_folder_keeps_its_list() {
        let h = home("pooled");
        claude_dir(&h.0, "work");
        let raw = "main work";
        let found = find(&h.0, &|| Ok(raw.into())).unwrap();
        assert_eq!(super::pool(raw, &found.accounts), Ok(vec!["main".to_string(), "work".to_string()]));
    }

    /// #1815: the smallest `N` from 2 up that no entry holds, a folder or a file, made 0700 and
    /// empty; the next call takes the next.
    #[test]
    fn a_new_account_takes_the_smallest_free_number_from_2() {
        use std::os::unix::fs::PermissionsExt;
        let h = home("next");
        std::fs::write(h.0.join(".claude-3"), "").unwrap();
        let text = h.0.display().to_string();
        let (n, d) = next_folder(&text).unwrap();
        assert_eq!((n, d.clone()), (4, h.0.join(".claude-4")));
        let mode = std::fs::metadata(&d).unwrap().permissions().mode() & 0o7777;
        assert_eq!((mode, std::fs::read_dir(&d).unwrap().count()), (0o700, 0));
        assert_eq!(next_folder(&text).map(|(n, _)| n), Ok(5));
        let bare = h.0.join("bare");
        std::fs::create_dir_all(&bare).unwrap();
        assert_eq!(next_folder(&bare.display().to_string()).map(|(n, _)| n), Ok(2), "2 first");
    }

    /// #1815: only `<home>/.claude-<N>` as [`next_folder`] spells it, and a folder, is one it made.
    #[test]
    fn a_made_folder_is_home_claude_and_a_number_spelled_as_made() {
        let h = home("made");
        let text = h.0.display().to_string();
        for n in ["5", "06", "1", "b", "+7", "1000"] {
            std::fs::create_dir_all(h.0.join(format!(".claude-{n}"))).unwrap();
        }
        std::os::unix::fs::symlink(h.0.join(".claude-5"), h.0.join(".claude-8")).unwrap();
        let at = |s: &str| made_number(&text, &format!("{text}/{s}"));
        assert_eq!(at(".claude-5"), Some(5));
        assert_eq!(at(".claude-2"), Some(2), "a listed one too: added asks claude about the login");
        for s in [
            ".claude-06",
            ".claude-1",
            ".claude-b",
            ".claude-+7",
            ".claude-1000",
            ".claude-8",
            ".claude-9",
            ".claude-5/",
        ] {
            assert_eq!(at(s), None, "{s}");
        }
        assert_eq!(made_number(&text, &format!("{text}x/.claude-5")), None, "another home");
    }

    /// #1815: a folder's mark is its own entry's device and inode; a link to it, or a file, has
    /// none.
    #[test]
    fn a_made_mark_is_the_folders_own_device_and_inode() {
        use std::os::unix::fs::MetadataExt;
        let h = home("mark");
        let two = h.0.join(".claude-2");
        let m = std::fs::symlink_metadata(&two).unwrap();
        assert_eq!(made_mark(&two), Ok(format!("{}:{}", m.dev(), m.ino())));
        std::os::unix::fs::symlink(&two, h.0.join(".claude-8")).unwrap();
        let link = made_mark(&h.0.join(".claude-8"));
        assert!(link.as_ref().is_err_and(|e| e.ends_with(".claude-8 is not a folder")), "{link:?}");
        std::fs::write(two.join("history.jsonl"), "").unwrap();
        let file = made_mark(&two.join("history.jsonl"));
        assert!(file.is_err(), "{file:?}");
        let gone = made_mark(&h.0.join(".claude-9"));
        assert!(gone.as_ref().is_err_and(|e| e.contains("cannot read")), "{gone:?}");
    }

    /// #1815: the login check is `claude auth status`, the program given, under the folder, with
    /// no login the caller's environment holds: each of those variables is removed. #1846: for
    /// Claude Code's default, `None`, `CLAUDE_CONFIG_DIR` is removed too. #2541: profiles are read
    /// from the empty folder it is handed.
    #[test]
    fn claude_auth_status_runs_under_the_folder_with_no_login_from_the_env() {
        let main = auth_status(None, "claude", Path::new("/s/anthropic-none"));
        let cfg = main.get_envs().find(|(k, _)| *k == "CLAUDE_CONFIG_DIR").map(|(_, v)| v);
        assert_eq!(cfg, Some(None), "removed for Claude Code's default");
        let c = auth_status(Some(Path::new("/h/.claude-4")), "/o p/claude", Path::new("/s/anthropic-none"));
        assert_eq!(c.get_program(), "/o p/claude");
        assert_eq!(c.get_args().collect::<Vec<_>>(), ["auth", "status"]);
        let mut envs: Vec<(String, Option<String>)> = c
            .get_envs()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_string_lossy().into_owned())))
            .collect();
        envs.sort();
        let gone = |k: &str| (k.to_string(), None);
        assert_eq!(
            envs,
            [
                gone("ANTHROPIC_API_KEY"),
                gone("ANTHROPIC_AUTH_TOKEN"),
                ("ANTHROPIC_CONFIG_DIR".to_string(), Some("/s/anthropic-none".to_string())),
                gone("ANTHROPIC_FEDERATION_RULE_ID"),
                gone("ANTHROPIC_ORGANIZATION_ID"),
                gone("ANTHROPIC_PROFILE"),
                gone("CLAUDE_CODE_OAUTH_REFRESH_TOKEN"),
                gone("CLAUDE_CODE_OAUTH_TOKEN"),
                gone("CLAUDE_CODE_USE_ANTHROPIC_AWS"),
                gone("CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD"),
                gone("CLAUDE_CODE_USE_BEDROCK"),
                gone("CLAUDE_CODE_USE_FOUNDRY"),
                gone("CLAUDE_CODE_USE_MANTLE"),
                gone("CLAUDE_CODE_USE_VERTEX"),
                ("CLAUDE_CONFIG_DIR".to_string(), Some("/h/.claude-4".to_string())),
            ]
        );
    }

    /// #2606: the account's settings.json, then managed-settings.json and each *.json in
    /// managed-settings.d, are read for apiKeyHelper. A hidden file and one that is not .json are
    /// left out, a missing file sets nothing, and one that is no JSON is the error.
    #[test]
    fn an_api_key_helper_in_the_accounts_or_the_managed_settings_is_the_error() {
        let h = home("helper");
        let (dir, managed) = (h.0.join(".claude-2"), h.0.join("managed"));
        let drop_in = managed.join("managed-settings.d");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&drop_in).unwrap();
        let set = |p: &Path, text: &str| std::fs::write(p, text).unwrap();
        let said = |p: &Path| {
            let shown = crate::store::shown(p);
            Err(format!("{shown} sets apiKeyHelper, whose key outranks the account's sign-in"))
        };
        assert_eq!(api_key_helper(&managed, &dir), Ok(()), "no file");
        let user = dir.join("settings.json");
        set(&user, r#"{"model":"x"}"#);
        assert_eq!(api_key_helper(&managed, &dir), Ok(()), "a file without the key");
        set(&user, r#"{"apiKeyHelper":"/bin/false"}"#);
        assert_eq!(api_key_helper(&managed, &dir), said(&user));
        std::fs::remove_file(&user).unwrap();
        let top = managed.join("managed-settings.json");
        set(&top, r#"{"apiKeyHelper":"/bin/false"}"#);
        assert_eq!(api_key_helper(&managed, &dir), said(&top));
        std::fs::remove_file(&top).unwrap();
        set(&drop_in.join(".10-hidden.json"), r#"{"apiKeyHelper":"x"}"#);
        set(&drop_in.join("20-notes.txt"), r#"{"apiKeyHelper":"x"}"#);
        assert_eq!(
            api_key_helper(&managed, &dir),
            Ok(()),
            "a hidden file and one not .json are left out"
        );
        let part = drop_in.join("30-auth.json");
        set(&part, r#"{"apiKeyHelper":"x"}"#);
        assert_eq!(api_key_helper(&managed, &dir), said(&part));
        std::fs::remove_file(&part).unwrap();
        set(&user, "not json");
        let got = api_key_helper(&managed, &dir);
        let want = format!("cannot tell whether {} sets apiKeyHelper: not JSON: ", crate::store::shown(&user));
        assert!(got.as_ref().is_err_and(|e| e.starts_with(&want)), "{got:?}");
        std::fs::remove_file(&user).unwrap();
        std::fs::remove_dir_all(&drop_in).unwrap();
        set(&drop_in, "");
        let got = api_key_helper(&managed, &dir);
        let want = format!(
            "cannot tell whether {} holds a file that sets apiKeyHelper: ",
            crate::store::shown(&drop_in)
        );
        assert!(got.as_ref().is_err_and(|e| e.starts_with(&want)), "{got:?}");
    }

    /// #2606: the drop-ins are the `*.json` entries in name order, hidden ones left out, and an
    /// entry that fails to read is the error, as it could be one that sets the key.
    #[test]
    fn a_drop_in_entry_that_fails_to_read_is_the_error() {
        let d = std::path::Path::new("/managed-settings.d");
        let listed: [std::io::Result<std::path::PathBuf>; 4] = [
            Ok(d.join("b.json")),
            Ok(d.join(".h.json")),
            Ok(d.join("a.json")),
            Ok(d.join("c.txt")),
        ];
        assert_eq!(drop_ins(listed.into_iter()).unwrap(), [d.join("a.json"), d.join("b.json")]);
        let broken = [Ok(d.join("a.json")), Err(std::io::Error::other("entry unread"))];
        let got = drop_ins(broken.into_iter()).map_err(|e| e.to_string());
        assert_eq!(got, Err("entry unread".to_string()));
    }

    /// #2541: the checks' profile folder is made 0700 and empty under the root it is handed. One
    /// that holds a file, or a file in its place, is the error, and the file stays.
    #[test]
    fn the_profile_folder_is_made_private_and_must_be_empty() {
        use std::os::unix::fs::PermissionsExt;
        let h = home("noprofile");
        let root = h.0.join("tmux-cockpit");
        let dir = no_profile_dir(&root).unwrap();
        assert_eq!(dir, root.join("anthropic-none"));
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o7777;
        assert_eq!((mode, std::fs::read_dir(&dir).unwrap().count()), (0o700, 0));
        assert_eq!(no_profile_dir(&root), Ok(dir.clone()), "found again, as it is");
        std::fs::write(dir.join("active_config"), "x").unwrap();
        let shown = crate::store::shown(&dir);
        let full = format!("{shown} is not empty, so an Anthropic profile could be read from it");
        assert_eq!(no_profile_dir(&root), Err(full));
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::write(&dir, "").unwrap();
        let file = format!("{shown} is not a private folder: it is not a folder: remove it or pick another path");
        assert_eq!(no_profile_dir(&root), Err(file));
        assert!(std::fs::metadata(&dir).unwrap().is_file());
    }

    /// `sh -c <script>`, a stand-in for `claude auth status`.
    fn sh(script: &str) -> std::process::Command {
        let mut c = std::process::Command::new("sh");
        c.args(["-c", script]);
        c
    }

    /// #1815: exit 0 is logged in and 1 is not, as the docs give them: 1 with JSON whose
    /// `authMethod` is `none` (#1862). A crash exits 1 with no such JSON, so that is no answer, as
    /// any other end is, and says what it was.
    #[test]
    fn auth_status_exit_0_is_logged_in_1_is_not_and_any_other_end_says_why() {
        use std::time::Duration;
        let wait = Duration::from_secs(20);
        assert_eq!(auth_said(sh("echo '{}'; exit 0"), wait, || true), Ok(true));
        assert_eq!(auth_said(sh(r#"echo '{"authMethod":"none"}'; exit 1"#), wait, || true), Ok(false));
        assert_eq!(
            auth_said(sh("exit 1"), wait, || true),
            Err("sh auth status exited 1 with no output".into())
        );
        assert_eq!(auth_said(sh("exit 2"), wait, || true), Err("sh auth status exited 2".into()));
        assert_eq!(
            auth_said(sh("kill -9 $$"), wait, || true),
            Err("sh auth status was ended by a signal".into())
        );
        let slow = auth_said(sh("sleep 30"), Duration::from_millis(300), || true);
        assert_eq!(slow, Err("sh auth status gave no answer in 300ms".into()));
        let none = auth_said(std::process::Command::new("/nonexistent/zz-claude"), wait, || true);
        assert!(
            none.as_ref()
                .is_err_and(|e| e.starts_with("/nonexistent/zz-claude auth status could not run, ")),
            "{none:?}"
        );
    }

    /// #1817: once `go` is false the wait stops at once, says so, and kills the command with its
    /// group: here a sleep the shell started in the background, which wrote down its pid.
    #[test]
    fn auth_status_stops_once_go_is_false_and_kills_its_group() {
        use std::time::{Duration, Instant};
        let h = home("stop");
        let f = h.0.join("pid");
        let script = format!("sleep 30 & echo $! > '{}'; wait", f.display());
        let written = || std::fs::read_to_string(&f).is_ok_and(|s| s.ends_with('\n'));
        let t = Instant::now();
        let said = auth_said(sh(&script), Duration::from_secs(20), || !written());
        assert_eq!(said, Err("sh auth status was stopped".into()));
        assert!(t.elapsed() < Duration::from_secs(10), "stopped at once, not at the wait's end");
        let pid = std::fs::read_to_string(&f).unwrap().trim().to_string();
        let gone = (0..200).any(|_| {
            let comm = std::fs::read(format!("/proc/{pid}/comm"));
            let gone = !comm.is_ok_and(|c| c.trim_ascii_end() == b"sleep");
            if !gone {
                std::thread::sleep(Duration::from_millis(10));
            }
            gone
        });
        assert!(gone, "the shell's sleep {pid} went with its group");
    }

    /// #1862: exit 1 with anything but JSON whose `authMethod` is `none` is no answer, and says
    /// what came back: another `authMethod`, JSON without one, or output that is not JSON, escaped
    /// onto one line and cut to 120 chars. Nothing else of the JSON is shown: it can name the
    /// account.
    #[test]
    fn auth_status_exit_1_with_anything_but_auth_method_none_is_no_answer_and_says_what_came_back() {
        let wait = std::time::Duration::from_secs(20);
        let said = |out: &str| auth_said(sh(&format!("printf '%s' '{out}'; exit 1")), wait, || true);
        let why = |w: &str| -> Result<bool, String> { Err(format!("sh auth status exited 1 {w}")) };
        assert_eq!(
            said(r#"{"authMethod":"claude.ai","email":"zz-secret"}"#),
            why(r#"with authMethod "claude.ai", not none"#)
        );
        let no_method = why("with JSON that holds no authMethod string");
        assert_eq!(said(r#"{"loggedIn":false,"email":"zz-secret"}"#), no_method);
        assert_eq!(said(r#"{"authMethod":null}"#), no_method);
        assert_eq!(said(r#"["none"]"#), no_method);
        assert_eq!(
            said("TypeError: zz\n\tat x\u{1b}[2J\n"),
            why(r"with output that is not JSON: TypeError: zz\n\tat x\u{1b}[2J")
        );
        let long = "x".repeat(300);
        let cut = format!("with output that is not JSON: {}…", "x".repeat(119));
        assert_eq!(said(&long), why(&cut));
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
        use std::os::unix::fs::PermissionsExt;
        let h = home("reading");
        std::fs::create_dir_all(h.0.join(DIR).join("dir")).unwrap();
        // 0700, as the hook makes it, so the folder rule takes it (#1921)
        std::fs::set_permissions(h.0.join(DIR), std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(h.0.join(DIR).join("p1"), "1_2_3_-_-\n").unwrap();
        assert_eq!(reading(&h.0, "p1"), Ok(Some("1_2_3_-_-".to_string())));
        assert_eq!(reading(&h.0, "p2"), Ok(None), "no file");
        let e = reading(&h.0, "dir").unwrap_err();
        assert!(e.contains("accounts/dir: "), "{e}");
    }

    /// #1921: an `accounts/` folder the store refuses gives the store's refusal for every account:
    /// one open to others here. Made 0700, the same file is read.
    #[test]
    fn a_reading_in_a_folder_open_to_others_is_the_stores_refusal() {
        use std::os::unix::fs::PermissionsExt;
        let h = home("reading-wide");
        let dir = h.0.join(DIR);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("p1"), "1_2_3_-_-\n").unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let why = crate::store::present_dir(&dir, crate::store::euid()).unwrap_err();
        assert!(why.contains("is not a private folder"), "{why}");
        assert_eq!(reading(&h.0, "p1"), Err(why));
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(reading(&h.0, "p1"), Ok(Some("1_2_3_-_-".to_string())), "the same file, private");
    }

    /// #1921: an `accounts/` that is a link gives the store's refusal, though the folder it names
    /// holds the reading.
    #[test]
    fn a_reading_through_a_linked_folder_is_the_stores_refusal() {
        use std::os::unix::fs::PermissionsExt;
        let h = home("reading-link");
        let real = h.0.join("real");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(real.join("p1"), "1_2_3_-_-\n").unwrap();
        std::os::unix::fs::symlink(&real, h.0.join(DIR)).unwrap();
        let why = crate::store::present_dir(&h.0.join(DIR), crate::store::euid()).unwrap_err();
        assert!(why.contains("is not a private folder"), "{why}");
        assert_eq!(reading(&h.0, "p1"), Err(why));
    }

    #[test]
    fn two_full_windows_close_it_until_the_later_reset() {
        let r = format!("{}_100_{}_100_{}", T - 60, T + 600, T + 86400);
        assert_eq!(closed_for(&r, T), Some(86460));
    }

    /// #1725: the pool's names in its order, each an account. Unset, a name no account has and a
    /// name given twice are refused.
    #[test]
    fn the_pool_is_its_accounts_in_order() {
        let listed: Vec<(String, std::path::PathBuf)> = ["main", "2", "3", "work"]
            .map(|n| (n.to_string(), std::path::PathBuf::from(format!("/h/{n}"))))
            .to_vec();
        assert_eq!(
            super::pool(" 3  main\t2\n", &listed),
            Ok(vec!["3".into(), "main".into(), "2".into()])
        );
        assert_eq!(
            super::pool(" ", &listed),
            Err(r#"no @cockpit_pool: set it to the accounts the switch may use, in order, as in set -g @cockpit_pool "main 2 3""#.into())
        );
        assert_eq!(
            super::pool("main 9", &listed),
            Err(r#"@cockpit_pool names "9", which is not an account (cockpit-tui accounts lists them)"#.into())
        );
        assert_eq!(
            super::pool("main 2 main", &listed),
            Err(r#"@cockpit_pool names "main" twice"#.into())
        );
    }

    /// #1725: [`next_open`](super::next_open) over the pool `main 2 3` for a pane on `current`, at
    /// `T`, each account's reading as `kept` holds it: none when it is not there, and a file that
    /// cannot be read for `unreadable`.
    fn pick(current: &str, kept: &[(&str, &str)]) -> Result<String, String> {
        let pool = ["main", "2", "3"].map(String::from);
        let kept = |n: &str| match kept.iter().find(|(k, _)| *k == n) {
            Some((_, "unreadable")) => Err("zz cannot read".to_string()),
            Some((_, r)) => Ok(Some(r.to_string())),
            None => Ok(None),
        };
        super::next_open(&pool, current, &[], |n| super::said(kept(n), T, crate::data::Lines::NONE))
    }

    /// #1725: fill-first. The switch takes the first account in pool order that is open and is
    /// not the pane's own. An account with no reading, one whose windows have reset and one with a
    /// window open are open. With none open it names each with how long it stays closed. A reading
    /// it cannot read or that is no reading stops it, but only once the pick gets to that account.
    #[test]
    fn the_switch_takes_the_first_open_account_in_pool_order_but_its_own() {
        let full = format!("{}_100_{}_12_{}", T - 60, T + 7200, T + 86400);
        let reset = format!("{}_100_{}_-_-", T - 7200, T - 3600);
        let open = format!("{}_40_{}_12_{}", T - 60, T + 3600, T + 86400);
        assert_eq!(pick("3", &[]), Ok("main".into()), "pool order");
        assert_eq!(pick("main", &[]), Ok("2".into()), "not its own");
        let (full, reset, open) = (full.as_str(), reset.as_str(), open.as_str());
        assert_eq!(pick("main", &[("2", full)]), Ok("3".into()), "a closed account is passed");
        assert_eq!(pick("main", &[("2", full), ("3", reset)]), Ok("3".into()), "reset since");
        assert_eq!(pick("main", &[("2", full), ("3", open)]), Ok("3".into()), "a window open");
        assert_eq!(
            pick("main", &[("2", full), ("3", full)]),
            Err("no other account in @cockpit_pool is open: 2 closed 2h01m, 3 closed 2h01m".into())
        );
        assert_eq!(
            pick("main", &[("2", "unreadable")]),
            Err("account 2: cannot read its reading: zz cannot read, so the switch cannot tell whether it is open".into())
        );
        assert_eq!(
            pick("main", &[("2", "junk")]),
            Err(r#"account 2: not a reading: "junk", so the switch cannot tell whether it is open"#.into())
        );
        assert_eq!(pick("3", &[("2", "unreadable")]), Ok("main".into()), "2 is never read");
        let alone = super::next_open(&["main".to_string()], "main", &[], |_| super::Said::Nothing);
        assert_eq!(alone, Err("@cockpit_pool names no account but main".into()));
    }

    /// #2696: an account the switch passed over as not logged in is not picked, though its reading
    /// keeps it open, and with none open it is named among the closed ones, in pool order.
    #[test]
    fn the_switch_passes_over_an_account_it_was_told_is_not_logged_in() {
        let pool = ["main", "2", "3"].map(String::from);
        let full = format!("{}_100_{}_-_-", T - 60, T + 3600);
        let said = |n: &str| super::said(Ok((n == "3").then(|| full.clone())), T, crate::data::Lines::NONE);
        let out = |p: &[&str]| p.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        assert_eq!(super::next_open(&pool, "main", &out(&[]), said), Ok("2".into()));
        assert_eq!(super::next_open(&pool, "3", &out(&["main"]), said), Ok("2".into()));
        assert_eq!(
            super::next_open(&pool, "main", &out(&["2"]), said),
            Err("no other account in @cockpit_pool is open: 2 not logged in, 3 closed 1h01m".into())
        );
    }
}
