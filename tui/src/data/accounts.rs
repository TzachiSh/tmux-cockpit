//! The owner's Claude Code accounts are its config folders (#1814): `~/.claude`, Claude Code's
//! default, named [`MAIN`], and each `~/.claude-<name>` folder that is one ([`way_in`], #2714),
//! named by its suffix. Whether one is logged in is claude's answer ([`auth_status`]), never a file
//! cockpit looks for (#1846): a login in a folder's `.claude.json` says only that it was used. The
//! board names a pane's account from the dir its hooks recorded, and reads transcripts under each
//! account's `projects` too (`transcript::roots`). The folders are read again at each refresh, so
//! one made while the board runs is listed at its next one. Each account's newest status-line
//! reading is kept in the state folder's [`DIR`], and [`closed_for`] says how long it keeps the
//! account closed (#1603). [`named_folder`] and [`next_folder`] make a new account's folder for the picker's Add
//! account, [`auth_status`] asks claude whether its login finished, and [`trust`] gives main's
//! trust values to it, to each account `accounts start` opens a window on, and to the account
//! `accounts switch` moves a pane to (#1815, #1816, #1725).
use crate::refused::Refused;
use std::path::{Path, PathBuf};

pub(crate) mod due;
pub(crate) mod limit;
pub(crate) mod rename;
pub(crate) mod runs;
pub(crate) mod trust;
pub(crate) mod usage;

/// The account of `~/.claude`, Claude Code's default config folder.
pub const MAIN: &str = "main";

/// The account `name` as a screen shows it: its folder's name, as `account work` for `~/.claude-work`, and `main`.
/// [`UNSEEN`] is `account ?`.
pub(crate) fn shown(name: &str) -> String {
    if name == MAIN { name.into() } else { format!("account {name}") }
}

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

/// The empty file in an account's folder that says Add account made it, so that one with no login yet, or a login with
/// no email, is listed ([`way_in`]).
const MADE: &str = ".cockpit-made";

/// The most letters of a name typed for an account. A folder there already may have a longer one.
const TYPED_MAX: usize = 12;

/// Why no account can be made with the typed `name` under `home`: its letters, its length, or a folder that is there
/// already.
pub(crate) fn name_refused(home: &str, name: &str) -> Option<String> {
    let entry = folder_of(home, name);
    if name == MAIN {
        Some(format!("{MAIN} is ~/.claude, type another name"))
    } else if !crate::hook::subs::plain(name) {
        Some("only letters, digits, - and _".into())
    } else if name.len() > TYPED_MAX {
        Some(format!("at most {TYPED_MAX} letters"))
    } else if entry.symlink_metadata().is_ok() {
        Some(format!("~/{PREFIX}{name} exists already"))
    } else {
        None
    }
}

/// The folder for a new account `name`, made here under `home` with mode 0700 and [`MADE`] in it. Making a folder fails on any
/// entry already there, so it never takes one it did not make.
pub(crate) fn named_folder(home: &str, name: &str) -> Result<PathBuf, String> {
    if let Some(why) = name_refused(home, name) {
        return Err(why);
    }
    let d = folder_of(home, name);
    make(&d).map_err(|e| format!("cannot make {}: {e}", crate::store::shown(&d)))?;
    Ok(d)
}

fn make(d: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    std::fs::DirBuilder::new().mode(0o700).create(d)?;
    let made = std::fs::File::options().write(true).create_new(true).mode(0o600).open(d.join(MADE));
    made.map(drop).inspect_err(|_| {
        let _ = std::fs::remove_dir(d);
    })
}

/// Takes away a folder made here that no login window opened on, unless something else is in it by now.
pub(crate) fn unmake(d: &Path) {
    let _ = std::fs::remove_file(d.join(MADE));
    let _ = std::fs::remove_dir(d);
}

/// The smallest number from 2 up that no entry under `home` has as its name, which Add account gives with none typed.
pub(crate) fn next_number(home: &str) -> Option<u32> {
    (2..=LAST).find(|n| folder_of(home, &n.to_string()).symlink_metadata().is_err())
}

/// #1815: a new account's folder with the [`next_number`], made as [`named_folder`] makes one, and that number. Two
/// adds at once never share one.
pub(crate) fn next_folder(home: &str) -> Result<(String, PathBuf), String> {
    while let Some(n) = next_number(home) {
        let d = folder_of(home, &n.to_string());
        match make(&d) {
            Ok(()) => return Ok((n.to_string(), d)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("cannot make {}: {e}", crate::store::shown(&d))),
        }
    }
    Err(format!("no free ~/{PREFIX}<N> from 2 to {LAST}"))
}

pub(crate) fn folder_of(home: &str, name: &str) -> PathBuf {
    PathBuf::from(format!("{home}/{PREFIX}{name}"))
}

/// #1815: the name of the account whose folder under `home` is `dir`, when Add account made it: spelled as it spells one,
/// a folder, not a link, with [`MADE`] in it. `None` for any other path.
pub(crate) fn made_name<'a>(home: &str, dir: &'a str) -> Option<&'a str> {
    let name = dir.strip_prefix(&format!("{home}/{PREFIX}"))?;
    let d = Path::new(dir);
    let made = d.symlink_metadata().is_ok_and(|m| m.is_dir()) && d.join(MADE).is_file();
    (crate::hook::subs::plain(name) && name != MAIN && made).then_some(name)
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

/// #3408: whether the claude `pid` logs in with a key or token of its own, one of [`LOGIN_ENV`], and not with its folder's
/// login. Its hook asks. Claude Code hands them not every variable it has, `CLAUDE_CODE_OAUTH_TOKEN` never, so the
/// environment that it was started with is looked at too. No value leaves here. One that a settings file sets and the hooks
/// don't get stays unseen.
pub(crate) fn own_login(pid: Option<&str>) -> bool {
    let set = |v: &str| std::env::var_os(v).is_some_and(|v| !v.is_empty());
    let started = pid
        .and_then(|p| super::proc_bytes(p, "environ", super::CMDLINE_MAX))
        .unwrap_or_default();
    LOGIN_ENV.iter().any(|v| set(v)) || started.split(|b| *b == 0).any(names_login)
}

/// Whether `var`, `NAME=value`, sets one of [`LOGIN_ENV`] to something.
fn names_login(var: &[u8]) -> bool {
    let at = var.iter().position(|b| *b == b'=').unwrap_or(var.len());
    var.len() > at + 1 && LOGIN_ENV.iter().any(|v| v.as_bytes() == &var[..at])
}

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
    as_account(&mut c, dir, none);
    c
}

/// `c` with the environment in which a claude uses the login of the folder `dir`, as [`auth_status`] says it.
fn as_account(c: &mut std::process::Command, dir: Option<&Path>, none: &Path) {
    match dir {
        Some(d) => c.env("CLAUDE_CONFIG_DIR", d),
        None => c.env_remove("CLAUDE_CONFIG_DIR"),
    };
    for v in LOGIN_ENV {
        c.env_remove(v);
    }
    c.env("ANTHROPIC_CONFIG_DIR", none);
}

/// #2612: [`no_profile_dir`] under the state folder that `state` (`XDG_STATE_HOME`) and `home`
/// (`HOME`) name, or why there is none.
pub(crate) fn no_profile(state: Option<&str>, home: Option<&str>) -> Result<PathBuf, String> {
    crate::msg::state_root(state, home).and_then(|root| no_profile_dir(&root))
}

/// #2541: the name of [`no_profile_dir`]'s folder in the state folder's `tmux-cockpit/`.
pub(crate) const NO_PROFILE: &str = "anthropic-none";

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
pub(crate) fn api_key_helper(managed: &Path, dir: &Path) -> Result<(), Refused> {
    let unread = |p: &Path, why: String| {
        let shown = crate::store::home_path(&p.display().to_string());
        Refused::new(why, format!("nothing done, {shown} can't be read. Correct it, then try again"))
    };
    let mut files = vec![dir.join("settings.json"), managed.join("managed-settings.json")];
    let drop_in = managed.join("managed-settings.d");
    let listed = match std::fs::read_dir(&drop_in) {
        Ok(entries) => drop_ins(entries.map(|e| e.map(|e| e.path()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    };
    files.extend(listed.map_err(|e| {
        let shown = crate::store::shown(&drop_in);
        unread(
            &drop_in,
            format!("cannot tell whether {shown} holds a file that sets apiKeyHelper: {e}"),
        )
    })?);
    for file in files {
        let shown = crate::store::shown(&file);
        let cannot = |why: String| unread(&file, format!("cannot tell whether {shown} sets apiKeyHelper: {why}"));
        if !file.try_exists().map_err(|e| cannot(e.to_string()))? {
            continue;
        }
        if read_settings(&file).and_then(|text| sets_api_key_helper(&text)).map_err(cannot)? {
            return Err(Refused::new(
                format!("{shown} sets apiKeyHelper, whose key outranks the account's sign-in"),
                format!(
                    "{} sets apiKeyHelper, so a key would pay. Remove it there",
                    crate::store::home_path(&file.display().to_string())
                ),
            ));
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
    let mut more: Vec<(String, PathBuf)> = vec![];
    for e in entries {
        let file = e.file_name();
        let Some(name) = file.to_string_lossy().strip_prefix(PREFIX).map(str::to_string) else {
            continue;
        };
        let found = if name == MAIN {
            Err(format!("clashes with {MAIN}, the name of ~/.claude"))
        } else if !crate::hook::subs::plain(&name) {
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
/// Add account made it ([`MADE`]), it holds a `projects` folder, as a session of any
/// login leaves, its `.claude.json` holds a login ([`login`]), or `pool`, `@cockpit_pool`'s
/// value, names it. A `.claude.json` that `claude auth status` leaves holds no login, and one that
/// cannot be read is said in the reason, as is a pool that cannot be read. The reason ends with the
/// two ways in, the login as a shell runs it, the folder quoted
/// ([`sh_quote`](crate::msg::sh_quote)).
fn way_in(home: &Path, name: &str, dir: &Path, pool: &mut dyn FnMut() -> Result<String, String>) -> Result<(), String> {
    if dir.join(MADE).is_file() || dir.join("projects").is_dir() {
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
    if let Some(why) = dir.and_then(|d| renamed(Path::new(d))) {
        return Err(why);
    }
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

/// Why nothing of cockpit's starts on the folder `dir` now, as a rename is at work on it ([`rename::under_way`]).
pub(crate) fn renamed(dir: &Path) -> Option<String> {
    let var = |k| std::env::var(k).ok();
    let root = crate::store::state_root(var("XDG_STATE_HOME").as_deref(), var("HOME").as_deref())?;
    rename::under_way(&root, dir)
}

/// The name of the account in `listed` whose dir is `cfg`, a pane's `@cockpit_cfg`, resolved; an
/// empty `cfg` is Claude Code's default dir. `?` when `unseen`: the pane's hooks saw no dir, so the default is
/// not assumed, or a login that is not the dir's (#3408). `None` when no account is listed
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

/// The name of an account nobody can tell. No listed name is this, so no reading is kept under it (#1603).
pub(crate) const UNSEEN: &str = "?";

/// #1603: the state folder's `tmux-cockpit/accounts/`. It holds one file per listed account,
/// named by it: its newest reading, in the form `@panestate_rl` has, and a newline. The status line of a
/// pane on that account writes it, and so does an answer to `/usage` ([`usage`]).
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
        .filter_map(|w| w.left)
        .max()
}

/// What a switch says when `@cockpit_pool` names no account to change to.
const NO_OTHER: &str = r#"no accounts to change to. Set them: set -g @cockpit_pool "main work""#;

/// #1725: the accounts `@cockpit_pool`, `raw`, names for the switch, in its order, each one of
/// `listed`. Unset or blank, a name no account has, or a name given twice is refused with why:
/// the switch moves no pane until the pool names where it may go, so an account left out, such as a
/// work login, never takes a pane.
pub(crate) fn pool(raw: &str, listed: &[(String, PathBuf)]) -> Result<Vec<String>, Refused> {
    let names: Vec<String> = raw.split_whitespace().map(String::from).collect();
    if names.is_empty() {
        return Err(Refused::new(
            r#"no @cockpit_pool: set it to the accounts the switch may use, in order, as in set -g @cockpit_pool "main 2 3""#,
            NO_OTHER,
        ));
    }
    for (i, n) in names.iter().enumerate() {
        if !listed.iter().any(|(l, _)| l == n) {
            return Err(Refused::new(
                format!("@cockpit_pool names {n:?}, no account (see the accounts picker)"),
                format!("@cockpit_pool has {n}, which is no account. Correct it in tmux.conf"),
            ));
        }
        if names[..i].contains(n) {
            return Err(Refused::new(
                format!("@cockpit_pool names {n:?} twice"),
                format!("@cockpit_pool has {n} twice. Correct it in tmux.conf"),
            ));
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
pub(crate) fn next_open(pool: &[String], current: &str, passed: &[String], said: impl Fn(&str) -> Said) -> Result<String, Refused> {
    let (mut closed, mut free) = (Vec::new(), Vec::new());
    for n in pool.iter().filter(|n| *n != current) {
        if passed.contains(n) {
            closed.push(format!("{n} not logged in"));
            free.push(format!("{n} isn't logged in"));
            continue;
        }
        match said(n) {
            s @ (Said::Unreadable(_) | Said::NotReading(_)) => {
                let why = s.words().unwrap_or_default();
                return Err(Refused::see_log(
                    format!("account {n}: {why}, so the switch cannot tell whether it is open"),
                    format!("the limits of {n} can't be read"),
                ));
            }
            s => match s.closed() {
                None => return Ok(n.clone()),
                Some(left) => {
                    closed.push(format!("{n} closed {}", super::fmt_dur(left)));
                    free.push(format!("{n} in {}", super::fmt_dur(left)));
                }
            },
        }
    }
    if closed.is_empty() {
        Err(Refused::new(format!("@cockpit_pool names no account but {current}"), NO_OTHER))
    } else {
        Err(Refused::new(
            format!("no other account in @cockpit_pool is open: {}", closed.join(", ")),
            format!("no other account is free: {}", free.join(", ")),
        ))
    }
}

/// #1604: whether `@cockpit_switch` asks for auto mode, the one mode rule of its two triggers: a
/// turn's end (`cockpit-tui accounts auto`) and an account's closing edge (the status line's). Unset or
/// `key`, the switch is the board's `m` alone: `false`. `auto`: `true`. Any other value, and a
/// tmux that does not answer, is an error.
pub(crate) fn switch_mode() -> Result<bool, String> {
    is_auto(&super::global_option("@cockpit_switch")?)
}

/// [`switch_mode`]'s rule for a value of `@cockpit_switch` already read.
pub(crate) fn is_auto(mode: &str) -> Result<bool, String> {
    match mode {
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
#[derive(Debug, PartialEq, Hash)]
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

    /// #3088: a word that changes when the login does, and holds nothing of it. Another build of
    /// the board may give another word for the same login, which only asks once more.
    pub(crate) fn mark(&self) -> String {
        use std::hash::{Hash, Hasher};
        let mut h = std::hash::DefaultHasher::new();
        self.hash(&mut h);
        format!("{:016x}", h.finish())
    }
}

/// #3088: whose a setup-token is, by the organization its answer named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Whose {
    /// The login's organization. Two accounts of one organization read the same.
    Same,
    /// Another organization's.
    Other,
    /// Either side is no UUID, so nothing is known: the API's docs do not show the header's form.
    Unknown,
}

/// The one rule of whose token was answered (#3088, #3089): `named`, the organization the answer
/// named, against `own`, the one of the login in the account's folder, without regard to case.
pub(crate) fn whose(own: Option<&str>, named: Option<&str>) -> Whose {
    let id = |s: Option<&str>| s.map(str::to_ascii_lowercase).filter(|s| crate::board::is_session_id(s));
    match (id(own), id(named)) {
        (Some(a), Some(b)) if a == b => Whose::Same,
        (Some(_), Some(_)) => Whose::Other,
        _ => Whose::Unknown,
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

/// [`login`] of account `name` in folder `dir`, off its [`account_config`].
pub(crate) fn login_at(name: &str, dir: &Path) -> Result<Option<Login>, String> {
    login(&account_config(Path::new(&home()?), name, dir))
}

/// The email of account `name`, whose dir is `dir`, for the board, which asks at each refresh: its file is read again only
/// once it changed. Empty where none can be read.
pub(crate) fn email(name: &str, dir: &Path) -> String {
    use std::{collections::HashMap, sync::Mutex, time::SystemTime};
    type Read = (Option<SystemTime>, u64, String);
    static READ: Mutex<Option<HashMap<PathBuf, Read>>> = Mutex::new(None);
    let Ok(home) = home() else { return String::new() };
    let path = account_config(Path::new(&home), name, dir);
    let Ok(m) = std::fs::metadata(&path) else { return String::new() };
    let (at, len) = (m.modified().ok(), m.len());
    let mut read = READ.lock().unwrap_or_else(|e| e.into_inner());
    let read = read.get_or_insert_default();
    if let Some((a, l, email)) = read.get(&path)
        && (*a, *l) == (at, len)
    {
        return email.clone();
    }
    let email = login(&path)
        .ok()
        .flatten()
        .map(|l| crate::pick::clean(&l.email))
        .unwrap_or_default();
    read.insert(path, (at, len, email.clone()));
    email
}

/// What an account's kept reading says at `now`, each window held against `lines`: the line
/// `cockpit-tui accounts` prints for the account, and its row in the accounts picker.
#[derive(Debug, PartialEq)]
pub(crate) enum Said {
    /// The file cannot be read, and why.
    Unreadable(String),
    /// No file: no status line and no `/usage` has given its limits yet.
    Nothing,
    /// The file's text, which is no reading.
    NotReading(String),
    /// Every window has reset since the reading.
    Reset,
    /// The windows still open, and how long the account stays closed, by [`closed_for`] or its
    /// plan limit. One of
    /// the two at least: in its grace a closed account has no window open.
    Open(Option<super::Allowance>, Option<u64>),
}

/// `limit` is how long the account's plan limit still closes it ([`limit::left`], #3089), which
/// holds whatever the reading says: windows that read open then are out of date, and are not said.
pub(crate) fn said(kept: Kept, limit: Option<u64>, now: u64, lines: super::Lines) -> Said {
    let read = match kept {
        Err(e) => Said::Unreadable(e),
        Ok(None) => Said::Nothing,
        Ok(Some(r)) if super::reading_fields(&r).is_none() => Said::NotReading(r),
        Ok(Some(r)) => match (super::Allowance::parse(&r, now, lines), closed_for(&r, now)) {
            (None, None) => Said::Reset,
            (open, closed) => Said::Open(open, closed),
        },
    };
    match (limit, read) {
        (None, s) => s,
        (l, Said::Open(open, closed @ Some(_))) => Said::Open(open, closed.max(l)),
        (l, _) => Said::Open(None, l),
    }
}

impl Said {
    /// #1604: how long the reading keeps the account closed, `None` while it does not: the one
    /// closed rule that the switch's pick ([`next_open`]), auto mode at a turn's end and
    /// the status line's closing edge read.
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
