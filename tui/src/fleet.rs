//! The fleet's two headless forms and the widths a row is drawn at. The widths
//! stay because `--rows` consumers size columns from them.
use crate::branch::{FolderFault, folder_fault};
use crate::data::{Pane, State, fmt_dur};
use crate::theme::Theme;

/// The glyph pair: status glyph + review mark, the two leading columns.
pub const MARK: u16 = 2;

#[derive(Debug, PartialEq, Clone, Copy)]
pub struct Profile {
    pub name: char,
    pub wher: u16,
    pub title: u16,
    pub doing: u16,
    pub age: u16,
    pub loc: u16,
    pub pm: u16,
}

/// R is the list's inner width. The caps come from the terminal, never a
/// constant, or a row overflows and silently drops ±.
pub fn profile(r: u16) -> Profile {
    if r >= 100 {
        Profile {
            name: 'C',
            wher: 11,
            title: 22,
            doing: 28,
            age: 5,
            loc: 20,
            pm: 10,
        }
    } else if r >= 68 {
        Profile {
            name: 'B',
            wher: 10,
            title: 20,
            doing: 24,
            age: 5,
            loc: 0,
            pm: 10,
        }
    } else {
        Profile {
            name: 'A',
            wher: 0,
            title: 20,
            doing: 20,
            age: 5,
            loc: 0,
            pm: 0,
        }
    }
}

/// Which optional columns a width drops, in drop order. The contract the
/// collapse-order test pins.
pub fn dropped(r: u16) -> Vec<&'static str> {
    let p = profile(r);
    ["loc", "pm", "where"]
        .into_iter()
        .filter(|c| match *c {
            "loc" => p.loc == 0,
            "pm" => p.pm == 0,
            _ => p.wher == 0,
        })
        .collect()
}

/// `--rows`, the headless tab-separated form the bash suite can diff.
pub fn rows_text(ps: &[Pane], th: &Theme) -> String {
    ps.iter()
        .map(|p| {
            format!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                th.glyph(p.state).0,
                p.id,
                p.wher,
                p.label(),
                if p.state == State::NeedsInput { &p.msg } else { &p.doing },
                p.since.map(fmt_dur).unwrap_or_default(),
                p.loc,
                p.pm
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn rows_json(ps: &[Pane]) -> String {
    let v: Vec<serde_json::Value> = ps
        .iter()
        .map(|p| {
            serde_json::json!({
                "id": p.id, "where": p.wher, "state": p.state.as_str(), "title": p.label(),
                "doing": p.doing, "said": p.said, "asked": p.asked, "msg": p.msg,
                "since": p.since, "loc": p.loc, "diff": p.pm, "review": p.review,
                "session": p.sess, "path": p.path, "dir": p.dir, "job": p.job,
            })
        })
        .collect();
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

fn usage() -> i32 {
    eprintln!("cockpit-tui: workdir [--source] needs one pane id like %3");
    2
}

/// `cockpit-tui workdir [--source] %N` (#500): the board's `dir` for that pane, alone on
/// one line, for scripts; with `--source`, `dir<TAB>source` (#1343). Exit 1 and nothing on
/// stdout when the pane is not there, is not an agent's or its dir is not on disk; exit 2
/// for a missing or malformed id.
pub fn workdir_main(args: &[String]) -> i32 {
    let ok = |p: &String| {
        p.strip_prefix('%')
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    let (source, args) = match args {
        [flag, rest @ ..] if flag == "--source" => (true, rest),
        _ => (false, args),
    };
    let [pane] = args else { return usage() };
    if !ok(pane) {
        return usage();
    }
    match crate::data::workdir(pane) {
        Some(w) if source => println!("{}\t{}", w.dir, w.source.as_str()),
        Some(w) => println!("{}", w.dir),
        None => return 1,
    }
    0
}

fn pane_usage() -> i32 {
    eprintln!("cockpit-tui: pane needs one name, with no newline or \\x1f in it");
    2
}

/// `cockpit-tui pane <name>` (#1408): the one pane whose own `@cockpit_role` is `<name>`, its
/// id alone on one line. Exit 1 and nothing on stdout when no pane holds the name or tmux is
/// not reachable; exit 3 when more than one does, each named on stderr and none printed, so a
/// script never takes the first; exit 2 for no name, an empty one, two, or one holding a
/// newline or a `\x1f`, which a pane's answer cannot carry whole.
pub fn pane_main(args: &[String]) -> i32 {
    let [name] = args else { return pane_usage() };
    if name.is_empty() || name.contains(['\n', '\u{1f}']) {
        return pane_usage();
    }
    let Some(ids) = crate::data::panes_named(name) else {
        eprintln!("cockpit-tui: tmux is not reachable");
        return 1;
    };
    match ids.as_slice() {
        [id] => {
            println!("{id}");
            0
        }
        [] => {
            eprintln!("cockpit-tui: no pane is named {name}");
            1
        }
        _ => {
            eprintln!("cockpit-tui: {} panes are named {name}: {}", ids.len(), ids.join(" "));
            3
        }
    }
}

fn label_usage() -> i32 {
    eprintln!("cockpit-tui: label needs one pane id like %3");
    2
}

/// `cockpit-tui label %N` (#1407): how a message names that pane, `session:window · title`,
/// cleaned for the terminal, alone on one line, for the shell's `label_ask`
/// (`scripts/lib/label.sh`). Any pane, an agent's or not. Always `·`, as the shell's own notes
/// spell it. Exit 1 and nothing on stdout when the pane is gone or tmux is not reachable;
/// exit 2 for a missing or malformed id, or a second argument.
pub fn label_main(args: &[String]) -> i32 {
    let [pane] = args else { return label_usage() };
    if !crate::panel::is_pane(pane) {
        return label_usage();
    }
    match crate::data::label_of(pane) {
        Some(l) => {
            println!("{}", l.spelled("·"));
            0
        }
        None => 1,
    }
}

/// `cockpit-tui accounts` (#1603): each account, its config folder (#1814), in their order, as
/// [`account_lines`] says it, then on stderr each folder it skipped and why. `accounts menu %N
/// <client>` shows those lines as a menu on the client, and `accounts start <name> %N` opens the
/// account's window (#1724). `accounts add %N` makes a new account's folder and opens a window
/// that logs in under it, which then runs `accounts added <dir> <dev>:<ino>` (#1815). Exit 1, the
/// reason on stderr, when there is no account, when `HOME` cannot be read, when the claude path
/// holds `=` or starts with `-`, when the folder `accounts start` would open in is gone or can't
/// be entered (#1796), or when tmux refuses the menu or the window, and 2 for any other
/// arguments. `accounts added` says each step it could not take and exits 1 then.
pub fn accounts_main(args: &[String]) -> i32 {
    let ok_client = |c: &str| !c.is_empty() && !c.chars().any(char::is_control);
    let run = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] => accounts_list(),
        ["menu", pane, client] if crate::panel::is_pane(pane) && ok_client(client) => accounts_menu(pane, client),
        ["start", name, pane] if crate::panel::is_pane(pane) => accounts_start(name, pane),
        ["add", pane] if crate::panel::is_pane(pane) => accounts_add(pane),
        ["added", dir] => return accounts_added(dir, None),
        ["added", dir, mark] => return accounts_added(dir, Some(*mark)),
        _ => {
            eprintln!(
                "cockpit-tui: accounts: usage: cockpit-tui accounts [menu %N <client> | start <name> %N | add %N | added <dir> [<dev>:<ino>]]"
            );
            return 2;
        }
    };
    match run {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("cockpit-tui: accounts: {e}");
            1
        }
    }
}

/// #1814: [`listed_lines`] on stdout, then a line on stderr for each `.claude` or `.claude-…`
/// entry that is no account, with why, so one that looks like an account says why it is not. A
/// script that reads the list gets the accounts alone. With no account, the skipped come before
/// the reason.
fn accounts_list() -> Result<(), String> {
    let found = crate::data::accounts::read()?;
    let lines = listed_lines(found.accounts);
    if let Ok((_, lines)) = &lines {
        lines.iter().for_each(|l| println!("{l}"));
    }
    for (p, why) in &found.skipped {
        eprintln!("cockpit-tui: accounts: skipped {}: {why}", crate::store::shown(p));
    }
    lines.map(drop)
}

/// The names of `listed`, the accounts, with [`account_lines`] for them, or why there are none.
fn listed_lines(listed: Vec<(String, std::path::PathBuf)>) -> Result<(Vec<String>, Vec<String>), String> {
    if listed.is_empty() {
        return Err("no account: no ~/.claude folder, and no ~/.claude-<name> holding a login".into());
    }
    let var = |k: &str| std::env::var(k).ok();
    let root = crate::msg::state_root(var("XDG_STATE_HOME").as_deref(), var("HOME").as_deref())?;
    let shown: Vec<(&str, String)> = listed.iter().map(|(n, d)| (n.as_str(), crate::store::shown(d))).collect();
    let read = |n: &str| crate::data::accounts::reading(&root, n);
    let lines = account_lines(
        &shown.iter().map(|(n, d)| (*n, d.as_str())).collect::<Vec<_>>(),
        read,
        crate::data::sessions::now(),
    );
    Ok((listed.into_iter().map(|(n, _)| n).collect(), lines))
}

/// #1724: [`menu_rows`] as a menu on `client`, over `pane`. tmux shows it and answers at once, so
/// an exit 1 here is tmux refusing the menu's arguments or target, not the user's choice.
fn accounts_menu(pane: &str, client: &str) -> Result<(), String> {
    let (names, lines) = listed_lines(crate::data::accounts::read()?.accounts)?;
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let rows = menu_rows(&names, &lines, pane);
    let mut args = vec![
        "display-menu",
        "-c",
        client,
        "-t",
        pane,
        "-T",
        "#[align=centre] start claude as ",
        "-x",
        "C",
        "-y",
        "C",
    ];
    args.extend(rows.iter().flatten().map(String::as_str));
    // #1815: an empty name is a separator, which takes no key and no command
    let add = add_row(pane);
    args.push("");
    args.extend(add.iter().map(String::as_str));
    crate::data::tmux_write(&args)
        .map(drop)
        .ok_or_else(|| "tmux showed no menu".to_string())
}

/// #1724: the menu's rows, one per account in `names`: its line after a space (tmux draws an item
/// whose name starts with `-` dim and runs nothing for it, and a name may start so), `#` doubled
/// as tmux reads the name as a format; `1` to `9` for the first nine and no key after; and
/// `accounts start` on the account and `pane`, run with `-E` so a start that fails shows its
/// reason as well as its exit status. The command holds the name and the pane id, which
/// hold nothing tmux or sh reads, and the binary's path, which waits in `@cockpit_tui_cmd`:
/// display-menu expands the command once, `##` to `#`, and run-shell expands it again after
/// tmux parsed it, so no path is parsed as a command (#1071).
pub fn menu_rows(names: &[&str], lines: &[String], pane: &str) -> Vec<[String; 3]> {
    let key = |i: usize| if i < 9 { (i + 1).to_string() } else { String::new() };
    names
        .iter()
        .zip(lines)
        .enumerate()
        .map(|(i, (n, l))| {
            [
                format!(" {}", crate::branch::fesc(l)),
                key(i),
                menu_cmd(&format!("start {n} {pane}")),
            ]
        })
        .collect()
}

/// #1815: the menu's last row, after a separator: `a` adds an account ([`accounts_add`]) on
/// `pane`.
pub fn add_row(pane: &str) -> [String; 3] {
    ["Add account".into(), "a".into(), menu_cmd(&format!("add {pane}"))]
}

/// A menu row's command: `accounts <args>`, as [`menu_rows`] says it is run.
fn menu_cmd(args: &str) -> String {
    format!("run-shell -b -E \"##{{@cockpit_tui_cmd}} accounts {args}\"")
}

/// #1724: a window for account `name`, as [`start_args`] builds it, after `pane`'s window and in
/// the folder the pane works in ([`pane_work`](crate::data::pane_work)), which its claude enters
/// itself (#1796). The account whose dir is
/// Claude Code's default, `~/.claude`, runs with `CLAUDE_CONFIG_DIR` unset, as the board names
/// that account for a pane whose hooks saw none: set, Claude Code would look for its global config
/// in that dir and not in home. [`run_under`](crate::data::accounts::run_under) builds the command
/// and says which claude paths it refuses. A folder tmux could not enter ([`folder_fault`],
/// #1796) is refused. Any other account then takes main's new trust values
/// ([`trust_from_main`], #1816); main is never written. The window opens whatever that did, and
/// only why it copied none is said.
fn accounts_start(name: &str, pane: &str) -> Result<(), String> {
    let listed = crate::data::accounts::read()?.accounts;
    let (_, dir) = listed
        .iter()
        .find(|(n, _)| n == name)
        .ok_or_else(|| format!("{name:?} is not an account"))?;
    let text = dir.to_str().ok_or_else(|| format!("{}: not UTF-8", dir.display()))?;
    let default = crate::data::default_config_dir().and_then(|d| std::fs::canonicalize(d).ok());
    let set = (default.as_ref() != Some(dir)).then_some(text);
    let (win, cwd) = pane_at(pane)?;
    let work = crate::data::pane_work(pane, &cwd).0;
    if let Some(fault) = folder_fault(&work.dir) {
        let why = match fault {
            FolderFault::Gone => "is gone",
            FolderFault::NoEntry => "can't be entered",
        };
        let shown = crate::store::shown(std::path::Path::new(&work.dir));
        return Err(format!("no window opened for {name}: {shown} {why}"));
    }
    let args = start_args(&win, name, &work.dir, set, &crate::panel::request::claude_path())?;
    if set.is_some()
        && let Err(e) = trust_from_main(name, dir).copy
    {
        eprintln!("cockpit-tui: accounts: {e}");
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    crate::data::tmux_write(&args)
        .map(drop)
        .ok_or_else(|| format!("tmux opened no window for {name}"))
}

/// #1724: the window `pane` is in and tmux's folder for it, or that it is not there.
fn pane_at(pane: &str) -> Result<(String, String), String> {
    let at = crate::data::tmux(&["display-message", "-p", "-t", pane, "#{window_id}\u{1f}#{pane_current_path}"]).unwrap_or_default();
    at.trim_end_matches('\n')
        .split_once('\u{1f}')
        .filter(|(w, _)| w.starts_with('@'))
        .map(|(w, c)| (w.to_string(), c.to_string()))
        .ok_or_else(|| format!("{pane} is not there"))
}

/// #1815: a new account. The next `~/.claude-<N>` is made
/// ([`next_folder`](crate::data::accounts::next_folder)), and a window after `pane`'s that logs
/// claude in under it ([`add_args`]), then runs the board's command, which the plugin keeps in
/// `@cockpit_tui_cmd` for the menu's rows, with the folder's mark
/// ([`made_mark`](crate::data::accounts::made_mark)) as it was made. When tmux opens no window the
/// folder, still empty, goes again.
fn accounts_add(pane: &str) -> Result<(), String> {
    let home = crate::data::accounts::home()?;
    let (win, _) = pane_at(pane)?;
    let cmd =
        crate::data::tmux_said(&["show-option", "-gqv", "@cockpit_tui_cmd"]).map_err(|e| format!("tmux gave no @cockpit_tui_cmd: {e}"))?;
    let cmd = cmd.trim_end_matches('\n');
    if cmd.is_empty() {
        return Err("@cockpit_tui_cmd is not set, which the plugin sets as it loads".into());
    }
    let (n, dir) = crate::data::accounts::next_folder(&home)?;
    let opened = dir
        .to_str()
        .ok_or_else(|| format!("{}: not UTF-8", dir.display()))
        .and_then(|d| {
            let mark = crate::data::accounts::made_mark(&dir)?;
            add_args(&win, &home, n, d, &mark, &crate::panel::request::claude_path(), cmd)
        })
        .and_then(|args| {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            crate::data::tmux_write(&args).ok_or_else(|| "tmux opened no window to log in".to_string())
        });
    if opened.is_err() {
        let _ = std::fs::remove_dir(&dir); // made empty above; the error says what failed
    }
    opened.map(drop)
}

/// #1815: new-window's arguments for account `n`'s login: after window `win`, named `add account
/// <n>`, in `home` (`#` doubled), running `claude auth login` under `dir`
/// ([`run_under`](crate::data::accounts::run_under)), then `board`, the board's command as the
/// shell reads it, on `accounts added <dir> <mark>`, whatever the login's exit: that step asks
/// claude itself, and `mark`, the folder as it was made, lets it remove the folder.
pub fn add_args(win: &str, home: &str, n: u32, dir: &str, mark: &str, claude: &str, board: &str) -> Result<Vec<String>, String> {
    use crate::msg::sh_quote;
    let login = crate::data::accounts::run_under(Some(dir), claude)?;
    let run = format!(
        "{login} auth login; exec {board} accounts added {} {}",
        sh_quote(dir),
        sh_quote(mark)
    );
    let name = format!("add account {n}");
    let at = crate::branch::fesc(home);
    Ok(
        ["new-window", "-a", "-t", win, "-n", name.as_str(), "-c", at.as_str(), run.as_str()]
            .map(String::from)
            .to_vec(),
    )
}

/// #1815: what a login window runs once its login ends, on the folder `accounts add` made and its
/// `mark`: each step's line, then `Enter closes this window` and a wait for it, so the window stays
/// to be read. 1 when a step failed.
fn accounts_added(dir: &str, mark: Option<&str>) -> i32 {
    let failed = added_steps(dir, mark);
    println!("Enter closes this window");
    let _ = std::io::stdin().read_line(&mut String::new()); // any answer, or none, closes it
    i32::from(failed)
}

/// #1815: `accounts added`'s steps on `dir`, each saying what it did; whether one failed. A path
/// that is no folder `accounts add` makes is left as it is
/// ([`made_number`](crate::data::accounts::made_number)). Whether the login finished is claude's
/// answer ([`auth_status`](crate::data::accounts::auth_status)), whatever kind of login it is. Not
/// logged in, the folder goes only while it still reads as `mark`, the one this add made
/// ([`made_mark`](crate::data::accounts::made_mark)); a call without that mark removes nothing.
/// With no answer it stays and no step runs. Logged in, it gets the plugin's hooks, then main's
/// trust values ([`trust_from_main`]), with each line that says what that did.
fn added_steps(dir: &str, mark: Option<&str>) -> bool {
    use crate::data::accounts;
    let say = |e: &str| eprintln!("cockpit-tui: accounts: {e}");
    let shown = crate::store::shown(std::path::Path::new(dir));
    let home = match accounts::home() {
        Ok(h) => h,
        Err(e) => {
            say(&e);
            return true;
        }
    };
    let Some(n) = accounts::made_number(&home, dir) else {
        say(&format!("{shown} is no folder accounts add makes, so it is left as it is"));
        return true;
    };
    let d = std::path::Path::new(dir);
    let status = accounts::auth_status(d, &crate::panel::request::claude_path());
    match accounts::auth_said(status, accounts::STATUS_WAIT) {
        Ok(true) => {}
        Ok(false) if mark.is_some_and(|m| accounts::made_mark(d).is_ok_and(|now| now == m)) => {
            match std::fs::remove_dir_all(d) {
                Ok(()) => say(&format!("the login did not finish, so no account was added and {shown} is removed")),
                Err(e) => say(&format!("the login did not finish, and {shown} cannot be removed: {e}")),
            }
            return true;
        }
        Ok(false) => {
            say(&format!(
                "the login is not finished: {shown} is not logged in, and it stays, as the mark of the Add account that made it did not come with this call"
            ));
            return true;
        }
        Err(e) => {
            say(&format!(
                "no word on whether {shown} is logged in, as {e}, so it is left as it is and no step ran"
            ));
            return true;
        }
    }
    println!("account {n} is logged in, its folder {shown}");
    let mut failed = false;
    match install_hooks(d) {
        Ok(()) => println!("its hooks are installed"),
        Err(e) => {
            say(&e);
            failed = true;
        }
    }
    let trust = trust_from_main(&n.to_string(), d);
    if let Some(seen) = &trust.seen {
        println!("{seen}");
    }
    match trust.copy {
        Ok(line) => println!("{line}"),
        Err(e) => {
            say(&e);
            failed = true;
        }
    }
    failed
}

/// #1816: what [`trust_from_main`] did. `seen` is the board's word that no claude runs on the
/// account, there when it went on to copy. `copy` is
/// [`copy_trust`](crate::data::accounts::trust::copy_trust)'s line, or why no trust was copied.
struct Trust {
    seen: Option<String>,
    copy: Result<String, String>,
}

/// #1815, #1816: main's trust values into account `name` at `dir`
/// ([`copy_trust`](crate::data::accounts::trust::copy_trust), main's config under `HOME`), once the
/// board can tell that no claude runs on it ([`agents_on`](crate::data::agents_on)). While one
/// runs there, or when the board cannot tell, it copies none and says why. The one rule for Add
/// account and `accounts start`.
fn trust_from_main(name: &str, dir: &std::path::Path) -> Trust {
    use crate::data::accounts;
    let not = |why: String| Trust {
        seen: None,
        copy: Err(why),
    };
    match crate::data::agents_on(name) {
        Err(e) => not(format!(
            "the board cannot tell whether a claude runs on account {name}, so no trust was copied: {e}"
        )),
        Ok(on) if !on.is_empty() => not(format!("claude runs on account {name} in {}, so no trust was copied", on.join(" "))),
        Ok(_) => Trust {
            seen: Some(format!(
                "no claude in tmux runs on account {name} as the board sees it; one started outside tmux, or in a pane whose cockpit hooks have not run on it, is not seen"
            )),
            copy: accounts::home().and_then(|home| accounts::trust::copy_trust(std::path::Path::new(&home), dir)),
        },
    }
}

/// #1815: the plugin's `install.sh --hooks` for the account at `dir`, CLAUDE_CONFIG_DIR set to it,
/// found by the plugin's folder that cockpit.tmux puts in TMUX_COCKPIT_DIR. Its lines go to the
/// window, and it reads no answer.
fn install_hooks(dir: &std::path::Path) -> Result<(), String> {
    let plugin = std::env::var_os("TMUX_COCKPIT_DIR").filter(|v| !v.is_empty()).ok_or(
        "TMUX_COCKPIT_DIR is not set, so the hooks were not installed: run install.sh --hooks with CLAUDE_CONFIG_DIR set to the folder",
    )?;
    let script = std::path::Path::new(&plugin).join("install.sh");
    let shown = crate::store::shown(&script);
    let st = std::process::Command::new(&script)
        .arg("--hooks")
        .env("CLAUDE_CONFIG_DIR", dir)
        .stdin(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("cannot run {shown}: {e}"))?;
    if st.success() {
        Ok(())
    } else {
        Err(format!("{shown} --hooks failed, {st}"))
    }
}

/// #1724: new-window's arguments for account `name`: after window `win`, in `path` (`#` doubled,
/// as tmux reads `-c` as a format), running `claude` under `dir`, or Claude Code's default for
/// `None` ([`run_under`](crate::data::accounts::run_under)). The window enters `path` itself
/// before claude starts ([`in_folder`](crate::resume::in_folder), #1796). When it can't, it
/// closes, and its message names the account and the folder: the pane cannot tell a folder that
/// is gone from one it can't enter, so it says both.
pub fn start_args(win: &str, name: &str, path: &str, dir: Option<&str>, claude: &str) -> Result<Vec<String>, String> {
    let run = crate::data::accounts::run_under(dir, claude)?;
    let why = format!("cockpit: claude for {name} did not start: {path} is gone or can't be entered");
    let run = crate::resume::in_folder(path, &why, &run);
    let at = crate::branch::fesc(path);
    Ok(["new-window", "-a", "-t", win, "-c", at.as_str(), run.as_str()]
        .map(String::from)
        .to_vec())
}

/// #1603: one line per account in `accounts`, a name and its folder as shown: its name and its
/// folder (#1814), each padded to the longest, then `closed 2h10m` while
/// [`closed_for`](crate::data::accounts::closed_for) keeps it closed, then its newest reading as
/// a tile draws it. `no reading` for an account with none, and `reset since its reading` for one
/// whose every window has reset since. A file that cannot be read, or whose text is not a
/// reading, says so with the text.
pub fn account_lines(accounts: &[(&str, &str)], reading: impl Fn(&str) -> crate::data::accounts::Kept, now: u64) -> Vec<String> {
    use crate::data::{Allowance, Lines, accounts::closed_for, reading_fields};
    let w = accounts.iter().map(|(n, _)| n.chars().count()).max().unwrap_or(0);
    let dw = accounts.iter().map(|(_, d)| d.chars().count()).max().unwrap_or(0);
    accounts
        .iter()
        .map(|&(n, d)| {
            let text = match reading(n) {
                Err(e) => format!("cannot read its reading: {e}"),
                Ok(None) => "no reading".to_string(),
                Ok(Some(r)) if reading_fields(&r).is_none() => format!("not a reading: {r:?}"),
                Ok(Some(r)) => {
                    let closed = closed_for(&r, now).map(|s| format!("closed {}", fmt_dur(s)));
                    let drawn = Allowance::parse(&r, now, Lines::NONE).map(|a| crate::board::allow_parts(&a));
                    let parts: Vec<String> = closed.into_iter().chain(drawn.into_iter().flatten().map(|(s, _)| s)).collect();
                    if parts.is_empty() {
                        "reset since its reading".to_string()
                    } else {
                        parts.join(" · ")
                    }
                }
            };
            format!("{n:<w$}  {d:<dw$}  {text}")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{account_lines, add_args, add_row, menu_rows, start_args};
    use crate::data::accounts::STRIPPED;

    const T: u64 = 1_793_700_000;

    #[test]
    fn each_account_says_closed_its_reading_or_none() {
        let open = format!("{}_40_{}_12_{}", T - 60, T + 3600, T + 86400);
        let full = format!("{}_100_{}_-_-", T - 60, T + 600);
        let reset = format!("{}_40_{}_-_-", T - 60, T - 600);
        let read = |n: &str| match n {
            "p1" => Ok(Some(open.clone())),
            "p22" => Ok(Some(full.clone())),
            "p3" => Ok(Some(reset.clone())),
            "p4" => Err("p4: Is a directory".to_string()),
            "p5" => Ok(Some("40_x".to_string())),
            _ => Ok(None),
        };
        let accounts = [
            ("p1", "/h/.claude"),
            ("p22", "/h/.claude-22"),
            ("p3", "/h/c3"),
            ("p4", "/h/.claude-4"),
            ("p5", "/h/.claude-5"),
            ("w", "/h/.claude-w"),
        ];
        assert_eq!(
            account_lines(&accounts, read, T),
            [
                "p1   /h/.claude     5h 60% 1h00m · 7d 88% 1d",
                "p22  /h/.claude-22  closed 11m · 5h 0% 10m",
                "p3   /h/c3          reset since its reading",
                "p4   /h/.claude-4   cannot read its reading: p4: Is a directory",
                "p5   /h/.claude-5   not a reading: \"40_x\"",
                "w    /h/.claude-w   no reading",
            ]
        );
    }

    #[test]
    fn a_menu_row_shows_each_accounts_line_and_starts_it_on_the_pane() {
        let full = format!("{}_100_{}_-_-", T - 60, T + 600);
        let read = |n: &str| if n == "p1" { Ok(Some(full.clone())) } else { Ok(None) };
        let names: Vec<String> = (1..=10).map(|i| format!("p{i}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let dirs: Vec<String> = (1..=10).map(|i| format!("/h/.claude-{i}")).collect();
        let accounts: Vec<(&str, &str)> = names.iter().zip(&dirs).map(|(n, d)| (*n, d.as_str())).collect();
        let rows = menu_rows(&names, &account_lines(&accounts, read, T), "%5");
        assert_eq!(
            rows[0],
            [
                " p1   /h/.claude-1   closed 11m · 5h 0% 10m",
                "1",
                "run-shell -b -E \"##{@cockpit_tui_cmd} accounts start p1 %5\""
            ]
        );
        assert_eq!(rows[1][..2], [" p2   /h/.claude-2   no reading", "2"]);
        assert_eq!(
            (rows.len(), rows[8][1].as_str(), rows[9][1].as_str()),
            (10, "9", ""),
            "a key for the first nine"
        );
        let named = menu_rows(&["p1"], &["p1  #(rm -rf ~)".to_string()], "%5");
        assert_eq!(named[0][0], " p1  ##(rm -rf ~)", "a line is a format");
        let dash = menu_rows(&["-w"], &["-w  no reading".to_string()], "%5");
        assert_eq!(dash[0][0], " -w  no reading", "a name may start with -, which tmux draws dim");
    }

    /// #1815: the menu's last row adds an account on the pane, run as an account's row is.
    #[test]
    fn the_add_row_adds_an_account_on_the_pane() {
        let want = ["Add account", "a", "run-shell -b -E \"##{@cockpit_tui_cmd} accounts add %5\""];
        assert_eq!(add_row("%5"), want);
    }

    /// #1815: the login window: after the pane's, named for the account, in home, `claude auth
    /// login` under its dir, then `accounts added` on it and its mark, each path one shell word.
    #[test]
    fn a_login_window_logs_in_under_the_dir_then_runs_added_on_it() {
        let dir = "/h/a b's #x/.claude-4";
        let args = add_args("@3", "/h/a b's #x", 4, dir, "64769:42", "/o p/claude", "'/b/ct'").unwrap();
        let run = format!(
            "env {STRIPPED} 'CLAUDE_CONFIG_DIR=/h/a b'\\''s #x/.claude-4' '/o p/claude' auth login; {}",
            "exec '/b/ct' accounts added '/h/a b'\\''s #x/.claude-4' '64769:42'"
        );
        let run = run.as_str();
        assert_eq!(
            args,
            ["new-window", "-a", "-t", "@3", "-n", "add account 4", "-c", "/h/a b's ##x", run]
        );
        let eq = add_args("@3", "/h", 4, "/h/.claude-4", "1:2", "/o=p/claude", "'/b/ct'");
        assert!(eq.is_err_and(|e| e.contains("holds =")), "run_under's refusal");
    }

    #[test]
    fn a_window_for_an_account_sets_its_dir_and_runs_claude_in_the_folder() {
        let args = start_args("@3", "2", "/w/a b's #x", Some("/h/.claude-2's"), "/o p/claude").unwrap();
        let guard = r#"'cd -- "$1" 2>/dev/null || { [ -z "$2" ] || tmux display-message -d 0 -l "$2"; exit 1; }; shift 2; exec "$@"'"#;
        let run = format!(
            "exec /bin/sh -c {guard} sh '/w/a b'\\''s #x' {} env {STRIPPED} {}",
            r"'cockpit: claude for 2 did not start: /w/a b'\''s ##x is gone or can'\''t be entered'",
            r"'CLAUDE_CONFIG_DIR=/h/.claude-2'\''s' '/o p/claude'"
        );
        assert_eq!(args, ["new-window", "-a", "-t", "@3", "-c", "/w/a b's ##x", run.as_str()]);
        let default = start_args("@3", "main", "/w", None, "claude").unwrap();
        let unset = format!(
            r"'cockpit: claude for main did not start: /w is gone or can'\''t be entered' env {STRIPPED} -u CLAUDE_CONFIG_DIR 'claude'"
        );
        assert_eq!(
            default[6],
            format!("exec /bin/sh -c {guard} sh '/w' {unset}"),
            "the default dir runs unset"
        );
    }
}
